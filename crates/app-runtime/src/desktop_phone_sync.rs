//! Device pairing and control status for the native desktop profile.
use crate::{
    desktop_capture_admission::CaptureAdmission, desktop_global_control::DesktopGlobalControl,
    desktop_root::now, profile::LocalProfile,
};
use memoweave_desktop::{
    DataDeviceCopy, DataRetentionDevice, DesktopView, PhoneControlObservation, PhonePairApproval, PhonePairCode,
    PhoneSyncDevice, PhoneSyncSettings, Readiness, SourceStatus, UiError, error,
};
use memoweave_domain::{
    BootId, DeviceId, Epochs, RunId, SourceRef, TimeMark, ports::LifecycleArtifacts,
};
use memoweave_ingestion::SourceStore;
use memoweave_lifecycle::{CopyKind, CopyRecord, DeletionCoordinator, retention::RetentionDevice};
use memoweave_policy::{DesiredState, ObservedState};
use memoweave_sync::{
    PurgeScope, SourceControl,
    cache_receipts::CacheReceiptLedger,
    control_ledger::{ControlAuthority, ControlLedger},
    device_trust::{DeviceBinding, DeviceTrust, TrustError},
    lan_discovery::{LanDiscoveryInfo, LanDiscoveryResponder},
    primary_host::PrimaryHost,
    primary_session::{
        AppliedPhoneControl, MobileCompanionProvider, PrimaryControls, PrimarySession,
        TimelineProvider, WorkViewProvider,
    },
    purge_ledger::PurgeLedger,
    transfers::{TransferError, TransferStore},
    transport::HostIdentity,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use std::{
    collections::{BTreeMap, BTreeSet},
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use zeroize::Zeroize;

#[path = "desktop_phone_capture.rs"]
mod capture;
use capture::CaptureLease;
#[path = "desktop_phone_stop.rs"]
mod stops;
use stops::PhoneStopCohort;
#[path = "desktop_phone_audio.rs"]
mod processing;
pub(crate) use processing::PhoneAudioServices;
#[path = "desktop_phone_work.rs"]
mod work;

fn trust_error(cause: TrustError) -> UiError {
    match cause {
        TrustError::Rejected => error(
            "phone_pairing_changed",
            "配对请求、设备权限或监听地址已变化，请刷新后再试。",
        ),
        TrustError::Transport => error(
            "phone_network_unavailable",
            "无法在此地址启动手机同步，请核对电脑的局域网地址和端口。",
        ),
        TrustError::Storage => unavailable(),
    }
}

fn unavailable() -> UiError {
    error("phone_sync_unavailable", "手机同步设置暂时无法读取或保存。")
}

fn local_host_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "MemoWeave-PC".to_owned())
}

#[cfg(windows)]
fn detect_windows_lan_ipv4() -> Option<std::net::Ipv4Addr> {
    #[repr(C)]
    struct MibIpAddrRow {
        dw_addr: u32,
        dw_index: u32,
        dw_mask: u32,
        dw_bcast_addr: u32,
        dw_reasm_size: u32,
        unused1: u16,
        w_type: u16,
    }
    #[repr(C)]
    struct MibIfRow {
        wsz_name: [u16; 256],
        dw_index: u32,
        dw_type: u32,
        dw_mtu: u32,
        dw_speed: u32,
        dw_phys_addr_len: u32,
        b_phys_addr: [u8; 8],
        dw_admin_status: u32,
        dw_oper_status: u32,
        dw_last_change: u32,
        dw_in_octets: u32,
        dw_in_ucast_pkts: u32,
        dw_in_nucast_pkts: u32,
        dw_in_discards: u32,
        dw_in_errors: u32,
        dw_in_unknown_protos: u32,
        dw_out_octets: u32,
        dw_out_ucast_pkts: u32,
        dw_out_nucast_pkts: u32,
        dw_out_discards: u32,
        dw_out_errors: u32,
        dw_out_qlen: u32,
        dw_descr_len: u32,
        b_descr: [u8; 256],
    }
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetIpAddrTable(p_ip_addr_table: *mut u8, pdw_size: *mut u32, b_order: i32) -> u32;
        fn GetIfEntry(p_if_row: *mut MibIfRow) -> u32;
    }

    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const NO_ERROR: u32 = 0;
    const IF_TYPE_ETHERNET_CSMACD: u32 = 6;
    const IF_TYPE_IEEE80211: u32 = 71;
    const IF_OPER_STATUS_OPERATIONAL: u32 = 5;

    let mut size: u32 = 0;
    let first = unsafe { GetIpAddrTable(std::ptr::null_mut(), &mut size, 0) };
    if (first != ERROR_INSUFFICIENT_BUFFER && first != NO_ERROR) || size < 4 || size > 1_048_576 {
        return None;
    }
    let mut buf = vec![0u8; size as usize];
    let rc = unsafe { GetIpAddrTable(buf.as_mut_ptr(), &mut size, 0) };
    if rc != NO_ERROR {
        return None;
    }
    let count = u32::from_ne_bytes(buf[0..4].try_into().ok()?) as usize;
    let row_size = std::mem::size_of::<MibIpAddrRow>();
    let max_rows = (buf.len().saturating_sub(4)) / row_size;
    let count = count.min(max_rows);

    let virtual_keywords = [
        "vethernet",
        "hyper-v",
        "wsl",
        "zerotier",
        "mihomo",
        "clash",
        "wintun",
        "sstap",
        "tailscale",
        "wireguard",
        "tap-windows",
        "openvpn",
        "vmware",
        "virtualbox",
        "vbox",
        "docker",
        "virtual",
        "loopback",
        "bluetooth",
        "npcap",
    ];

    let mut best: Option<(i32, std::net::Ipv4Addr)> = None;
    for i in 0..count {
        let offset = 4 + i * row_size;
        let row = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(offset) as *const MibIpAddrRow) };
        let ip = std::net::Ipv4Addr::from(row.dw_addr.to_ne_bytes());
        if !ip.is_private() || ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() {
            continue;
        }
        let octets = ip.octets();
        let mut score: i32 = if octets[0] == 192 && octets[1] == 168 {
            100
        } else if octets[0] == 10 {
            60
        } else {
            // 172.16.0.0/12
            40
        };
        if octets[3] == 1 {
            // Virtual bridge/host-only gateways frequently end in .1 (e.g., 172.20.x.1, 192.168.56.1)
            score -= 35;
        }
        let mut if_row: MibIfRow = unsafe { std::mem::zeroed() };
        if_row.dw_index = row.dw_index;
        if unsafe { GetIfEntry(&mut if_row) } == NO_ERROR {
            if if_row.dw_oper_status != IF_OPER_STATUS_OPERATIONAL {
                continue;
            }
            if if_row.dw_type == IF_TYPE_ETHERNET_CSMACD || if_row.dw_type == IF_TYPE_IEEE80211 {
                score += 40;
            } else {
                score -= 40;
            }
            let dlen = (if_row.dw_descr_len as usize).min(if_row.b_descr.len());
            let descr = String::from_utf8_lossy(&if_row.b_descr[..dlen]).to_ascii_lowercase();
            if virtual_keywords.iter().any(|kw| descr.contains(kw)) {
                score -= 120;
            }
        }
        if score <= 0 {
            continue;
        }
        if best.is_none_or(|(best_score, _)| score > best_score) {
            best = Some((score, ip));
        }
    }
    best.map(|(_, ip)| ip)
}

pub(crate) fn detect_local_lan_address() -> Option<String> {
    #[cfg(windows)]
    if let Some(ip) = detect_windows_lan_ipv4() {
        return Some(format!("{ip}:37277"));
    }
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    // UDP connect does not transmit any packets; the OS routing table selects the active LAN IPv4.
    for target in ["192.168.1.1:80", "192.0.2.1:80", "10.255.255.1:80", "172.16.0.1:80"] {
        if socket.connect(target).is_ok()
            && let Ok(std::net::SocketAddr::V4(local)) = socket.local_addr()
        {
            let ip = local.ip();
            if ip.is_private() && !ip.is_loopback() && !ip.is_unspecified() {
                return Some(format!("{ip}:37277"));
            }
        }
    }
    None
}

/// Android heartbeats every 15s while recording (`CAPTURE_CONTROL_INTERVAL_MS`).
/// Keep TTL comfortably above 2 missed heartbeats so live recording never flickers,
/// while force-stopped or out-of-range phones expire promptly out of `手机收音中`.
pub(crate) const ACTIVE_RECEIPT_TTL_MS: u64 = 40_000;

struct ControlProof {
    version: memoweave_sync::ControlVersion,
    restriction: Option<PhoneRestriction>,
    trust_generation: u64,
    active_until: Option<chrono::DateTime<chrono::Utc>>,
    observed_at: Instant,
    observation: PhoneControlObservation,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PhoneRestriction {
    GlobalStop(RunId),
    CapturePause(RunId),
}
impl PhoneRestriction {
    fn operation(self) -> RunId {
        match self {
            Self::GlobalStop(op) | Self::CapturePause(op) => op,
        }
    }
}

struct PhoneControlState {
    profile: Arc<LocalProfile>,
    lifecycle: Arc<DeletionCoordinator>,
    global: Arc<DesktopGlobalControl>,
    trust: Arc<DeviceTrust>,
    ledger: ControlLedger,
    cache_receipts: CacheReceiptLedger,
    purges: PurgeLedger,
    admission: Arc<CaptureAdmission>,
    capture_edits: Mutex<()>,
    leases: Mutex<BTreeMap<String, CaptureLease>>,
    paused_devices: Mutex<BTreeSet<String>>,
    receipts: Mutex<BTreeMap<String, ControlProof>>,
    global_stop: Mutex<Option<PhoneStopCohort>>,
    capture_pause: Mutex<Option<PhoneStopCohort>>,
    active_receipt_ttl_ms: AtomicU64,
    state_changed: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

impl PhoneControlState {
    fn effective_observed<'a>(&self, proof: &'a ControlProof, now_instant: Instant) -> &'a str {
        let raw = proof.observation.observed.as_str();
        if raw == "active" {
            let ttl = Duration::from_millis(self.active_receipt_ttl_ms.load(Ordering::Acquire));
            if now_instant.saturating_duration_since(proof.observed_at) > ttl {
                return "stopped";
            }
        }
        raw
    }

    fn notify_state_changed(&self) {
        let callback = self
            .state_changed
            .lock()
            .ok()
            .and_then(|slot| slot.clone());
        if let Some(cb) = callback {
            cb();
        }
    }
    fn expect_global_stop(&self, operation: RunId) {
        if let Ok(mut stopped) = self.global_stop.lock()
            && self.global.applied_stop_operation().ok().flatten() == Some(operation)
            && stopped
                .as_ref()
                .is_none_or(|current| current.operation != operation)
            && let Ok(paired) = self.trust.paired_devices()
        {
            *stopped = Some(PhoneStopCohort::new(
                operation,
                paired
                    .into_iter()
                    .map(|device| (device.device_id, device.generation)),
            ));
        }
    }

    fn context(&self) -> Result<(Epochs, Option<PhoneRestriction>), TransferError> {
        let stamp = self
            .profile
            .policy()
            .cache_stamp()
            .map_err(|_| TransferError::Denied)?;
        if stamp.epochs.deletion != self.lifecycle.deletion_epoch()
            || !self.profile.policy().cache_is_current(&stamp)
        {
            return Err(TransferError::Denied);
        }
        let stop = self
            .global
            .applied_stop_operation()
            .map_err(|_| TransferError::Denied)?;
        let restriction = if let Some(stop) = stop {
            Some(PhoneRestriction::GlobalStop(stop))
        } else if self.admission.capture_paused() {
            self.capture_pause
                .lock()
                .map_err(|_| TransferError::Denied)?
                .as_ref()
                .map(|pause| PhoneRestriction::CapturePause(pause.operation))
        } else {
            None
        };
        Ok((stamp.epochs, restriction))
    }

    fn resolve(
        &self,
        device: DeviceId,
        epochs: Epochs,
        restriction: Option<PhoneRestriction>,
    ) -> Result<PrimaryControls, TransferError> {
        let trust = self
            .trust
            .current(device)
            .map_err(|_| TransferError::Denied)?;
        let deletions = self
            .lifecycle
            .device_deletions(device, epochs.deletion)
            .map_err(|_| TransferError::Denied)?;
        let purges = match deletions.as_deref() {
            Some(deletions) => self.purges.pending(
                device,
                trust.generation,
                deletions.iter().map(|deletion| {
                    (
                        deletion.operation_id,
                        match deletion.artifacts {
                            LifecycleArtifacts::BinaryOnly => PurgeScope::BinaryOnly,
                            LifecycleArtifacts::AllArtifacts => PurgeScope::AllArtifacts,
                        },
                        deletion.targets.as_slice(),
                    )
                }),
            )?,
            None => vec![],
        };
        let cleanup_only = !purges.is_empty();
        if restriction.is_none() && !cleanup_only {
            self.ensure_persistent_lease_on_reconnect(device, trust.generation);
        }
        let active_until = if restriction.is_none() && !cleanup_only {
            self.active_until(device, trust.generation, &epochs)
        } else {
            None
        };
        let retention = self.profile.retention();
        // Stop and deletion controls must still travel during a pending policy
        // write. PhoneRead separately denies new snapshots until it commits.
        let retention_revision = retention.policy().map_err(|_| TransferError::Denied)?.revision;
        let retention_current = || retention.policy()
            .is_ok_and(|policy| policy.revision == retention_revision);
        let has_capture = active_until.is_some();
        let proposed = self.ledger.resolve(
            device,
            ControlAuthority {
                epochs: epochs.clone(),
                stop_operation: restriction.map(PhoneRestriction::operation),
                retention_revision,
            },
            vec![SourceControl {
                source_id: format!("phone-microphone:{device}"),
                desired: if matches!(restriction, Some(PhoneRestriction::GlobalStop(_))) {
                    DesiredState::Stopped
                } else if has_capture {
                    DesiredState::Active
                } else {
                    DesiredState::Paused
                },
                active_until: active_until.clone(),
            }],
            purges,
            has_capture.then_some(trust.generation),
            retention_current,
        )?;
        if !retention_current()
            || self.trust.check(device, trust.generation).is_err()
            || self.context()? != (epochs.clone(), restriction)
            || restriction.is_none()
                && !cleanup_only
                && self
                    .active_until(device, trust.generation, &epochs)
                    .map(|mark| mark.utc)
                    != active_until.map(|mark| mark.utc)
        {
            return Err(TransferError::Denied);
        }
        Ok(proposed)
    }

    fn observe(&self, receipt: AppliedPhoneControl) {
        let Ok((epochs, restriction)) = self.context() else {
            return;
        };
        let Ok(expected) = self.resolve(receipt.device, epochs, restriction) else {
            return;
        };
        if expected.control != receipt.control
            || expected.retention_revision != receipt.retention_revision
            || self
                .trust
                .check(receipt.device, receipt.trust_generation)
                .is_err()
        {
            return;
        }
        if receipt.cache_receipts.tasks || receipt.cache_receipts.timeline {
            let _ = self.cache_receipts.confirm(
                receipt.device,
                receipt.trust_generation,
                receipt.retention_revision,
                &receipt.control,
                receipt.cache_receipts,
                || self.trust.check(receipt.device, receipt.trust_generation).is_ok(),
            );
        }
        if !receipt.purge_receipts.is_empty() {
            let _ = self.purges.confirm(
                receipt.device,
                receipt.trust_generation,
                &receipt.control,
                &receipt.purge_receipts,
                || {
                    self.trust
                        .check(receipt.device, receipt.trust_generation)
                        .is_ok()
                        && self.context().is_ok_and(|(current, stop)| {
                            current == receipt.control.epochs && stop == restriction
                        })
                },
            );
            return;
        }
        let Some(position) = receipt.positions.first() else {
            return;
        };
        let active_until = expected
            .sources
            .first()
            .and_then(|source| source.active_until.as_ref())
            .map(|mark| mark.utc);
        if let Some(until) = active_until
            && self
                .ledger
                .confirm_capture(
                    receipt.device,
                    receipt.trust_generation,
                    &receipt.control,
                    || {
                        self.trust
                            .check(receipt.device, receipt.trust_generation)
                            .is_ok()
                            && self.context().is_ok_and(|(epochs, stop)| {
                                epochs == receipt.control.epochs && stop.is_none()
                            })
                            && self
                                .active_until(
                                    receipt.device,
                                    receipt.trust_generation,
                                    &receipt.control.epochs,
                                )
                                .is_some_and(|mark| mark.utc == until)
                    },
                )
                .is_err()
        {
            return;
        }
        let state = match position.observed {
            ObservedState::Active => "active",
            ObservedState::Paused => "paused",
            ObservedState::Stopped if position.stopped_at.is_some() => "stopped",
            ObservedState::Unavailable => "unavailable",
            _ => "unknown",
        };
        let last_sequence = position.last_source.as_ref().map(|source| source.sequence);
        let cohort = match restriction {
            Some(PhoneRestriction::GlobalStop(operation)) if state == "stopped" => {
                self.expect_global_stop(operation);
                Some((&self.global_stop, operation))
            }
            Some(PhoneRestriction::CapturePause(operation))
                if matches!(state, "paused" | "stopped") && position.stopped_at.is_some() =>
            {
                Some((&self.capture_pause, operation))
            }
            _ => None,
        };
        if let Some((cohort, operation)) = cohort
            && let Ok(mut cohort) = cohort.lock()
            && let Some(cohort) = cohort.as_mut()
        {
            cohort.confirm(
                operation,
                receipt.device,
                receipt.trust_generation,
                last_sequence,
            );
        }
        let mut updated = false;
        if let Ok(mut receipts) = self.receipts.lock() {
            let key = receipt.device.to_string();
            if receipts.get(&key).is_some_and(|old| {
                old.trust_generation == receipt.trust_generation
                    && old.version.version > receipt.control.version
            }) {
                return;
            }
            receipts.insert(
                key,
                ControlProof {
                    trust_generation: receipt.trust_generation,
                    restriction,
                    active_until,
                    observed_at: Instant::now(),
                    observation: PhoneControlObservation {
                        version: receipt.control.version,
                        observed: state.to_owned(),
                        received_at: now(),
                        matches_current: true,
                        last_sequence,
                    },
                    version: receipt.control,
                },
            );
            updated = true;
        }
        if updated {
            self.notify_state_changed();
        }
    }
}

pub(crate) struct DesktopPhoneSync {
    state: Arc<PhoneControlState>,
    transfers: Arc<TransferStore>,
    boot_id: BootId,
    host: Mutex<Option<PrimaryHost>>,
    lan_discovery: Mutex<Option<LanDiscoveryResponder>>,
    processing: Option<processing::PhoneAudioWorker>,
    work_view: WorkViewProvider,
    timeline: Option<TimelineProvider>,
    mobile_companion: Mutex<Option<Arc<dyn MobileCompanionProvider>>>,
    perception: std::sync::OnceLock<Arc<crate::perception_policy::PerceptionStore>>,
}

fn retention_devices(bindings: &[DeviceBinding]) -> Vec<RetentionDevice> {
    let mut devices: Vec<_> = bindings.iter().map(|binding| RetentionDevice {
        device: binding.device_id,
        trust_generation: binding.generation,
    }).collect();
    devices.sort_unstable();
    devices
}

const LISTENER_PREF_DOC: &str = "phone-sync-listener.aead";
const LISTENER_PREF_PURPOSE: &str = "SYN-phone-sync-listener-v1";

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PhoneSyncListenerPref {
    auto_start: bool,
    preferred_address: Option<String>,
}

fn load_listener_pref(profile: &LocalProfile) -> Option<PhoneSyncListenerPref> {
    let doc = profile
        .protected_document(LISTENER_PREF_DOC, LISTENER_PREF_PURPOSE)
        .ok()?;
    let bytes = doc.read().ok()??;
    serde_json::from_slice(&bytes).ok()
}

fn save_listener_pref(
    profile: &LocalProfile,
    auto_start: bool,
    preferred_address: Option<String>,
) {
    let resolved_addr = preferred_address.or_else(|| {
        load_listener_pref(profile).and_then(|existing| existing.preferred_address)
    });
    let pref = PhoneSyncListenerPref {
        auto_start,
        preferred_address: resolved_addr,
    };
    if let Ok(doc) = profile.protected_document(LISTENER_PREF_DOC, LISTENER_PREF_PURPOSE)
        && let Ok(bytes) = serde_json::to_vec(&pref)
    {
        let _ = doc.write(&bytes);
    }
}

impl DesktopPhoneSync {
    pub fn retention_devices(&self) -> Result<Vec<RetentionDevice>, UiError> {
        let bindings = self.state.trust.known_devices().map_err(trust_error)?;
        Ok(retention_devices(&bindings))
    }

    pub fn with_retention_devices<T>(
        &self,
        confirm: impl FnOnce(Vec<RetentionDevice>) -> Result<T, UiError>,
    ) -> Result<T, UiError> {
        self.state.trust.with_known_devices(|bindings| confirm(retention_devices(&bindings)))
            .map_err(trust_error)?
    }

    pub fn retention_cache_status(
        &self,
        devices: &[RetentionDevice],
        revision: Option<u64>,
    ) -> Result<Vec<DataRetentionDevice>, UiError> {
        let known: BTreeMap<_, _> = self.state.trust.known_devices().map_err(trust_error)?
            .into_iter()
            .map(|binding| (binding.device_id, binding))
            .collect();
        devices.iter().map(|device| {
            let confirmed = revision.map(|revision| {
                self.state.cache_receipts.confirmed(device.device, device.trust_generation, revision)
            }).transpose().map_err(|_| unavailable())?.unwrap_or_default();
            Ok(DataRetentionDevice {
                device: device.device,
                trust_generation: device.trust_generation,
                unpaired: known.get(&device.device)
                    .is_none_or(|binding| binding.revoked || binding.generation != device.trust_generation),
                tasks_confirmed: confirmed.tasks,
                timeline_confirmed: confirmed.timeline,
            })
        }).collect()
    }

    fn deletion_origins<'a>(
        &self,
        sources: impl Iterator<Item = &'a SourceRef>,
    ) -> Result<Vec<(DeviceBinding, Vec<SourceRef>)>, UiError> {
        let mut known = self
            .state
            .trust
            .known_devices()
            .map_err(trust_error)?
            .into_iter()
            .map(|binding| (binding.device_id, (binding, Vec::new())))
            .collect::<BTreeMap<_, _>>();
        for source in sources {
            if let Some((_, targets)) = known.get_mut(&source.device_id) {
                targets.push(source.clone());
            }
        }
        Ok(known
            .into_values()
            .filter(|(_, sources)| !sources.is_empty())
            .collect())
    }

    pub fn deletion_copy_inventory<'a>(
        &self,
        sources: impl Iterator<Item = &'a SourceRef>,
    ) -> Result<Vec<CopyRecord>, UiError> {
        Ok(self
            .deletion_origins(sources)?
            .into_iter()
            .map(|(binding, targets)| CopyRecord {
                id: crate::event_details::stable_id(&("phone-origin-copy-v1", binding.device_id)),
                kind: CopyKind::PairedDevice {
                    device_id: binding.device_id,
                    online: false,
                },
                sources: targets,
            })
            .collect())
    }

    pub fn deletion_copy_status(
        &self,
        operation: Option<RunId>,
        targets: &[SourceRef],
    ) -> Result<Vec<DataDeviceCopy>, UiError> {
        self.deletion_origins(targets.iter())?
            .into_iter()
            .map(|(binding, targets)| {
                let confirmed_targets = match operation {
                    Some(operation) => self
                        .state
                        .purges
                        .confirmed_targets(
                            binding.device_id,
                            binding.generation,
                            operation,
                            &targets,
                        )
                        .map_err(|_| unavailable())?,
                    None => 0,
                };
                Ok(DataDeviceCopy {
                    device: binding.device_id,
                    trust_generation: binding.generation,
                    unpaired: binding.revoked,
                    target_count: targets.len() as u32,
                    confirmed_targets: confirmed_targets as u32,
                })
            })
            .collect()
    }

    pub fn open(
        profile: Arc<LocalProfile>,
        lifecycle: Arc<DeletionCoordinator>,
        global: Arc<DesktopGlobalControl>,
        sources: Arc<SourceStore>,
        admission: Arc<CaptureAdmission>,
        audio: Option<PhoneAudioServices>,
        tasks: Arc<memoweave_tasks::TaskRepository>,
    ) -> Result<Self, UiError> {
        let writer = profile
            .storage()
            .module_writer("SYN")
            .map_err(|_| unavailable())?;
        let reader = profile.storage().read_view();
        let trust = Arc::new(
            DeviceTrust::open(writer.clone(), profile.storage().read_view())
                .map_err(trust_error)?,
        );
        let ledger = ControlLedger::open(writer.clone(), &reader).map_err(|_| unavailable())?;
        let cache_receipts = CacheReceiptLedger::new(writer.clone(), profile.storage().read_view());
        let purges = PurgeLedger::open(writer.clone(), &reader).map_err(|_| unavailable())?;
        if lifecycle.unfinished_local().is_ok_and(|pending| pending.is_empty())
            && let Ok(known) = trust.known_devices()
            && !known.is_empty()
        {
            crate::agent_background::extend_missing_phone_grants(
                &profile,
                known.into_iter().map(|device| device.device_id),
            );
        }
        let state = Arc::new(PhoneControlState {
            profile,
            lifecycle,
            global,
            trust,
            ledger,
            cache_receipts,
            purges,
            admission,
            capture_edits: Mutex::new(()),
            leases: Mutex::new(BTreeMap::new()),
            paused_devices: Mutex::new(BTreeSet::new()),
            receipts: Mutex::new(BTreeMap::new()),
            global_stop: Mutex::new(None),
            capture_pause: Mutex::new(None),
            active_receipt_ttl_ms: AtomicU64::new(ACTIVE_RECEIPT_TTL_MS),
            state_changed: Arc::new(Mutex::new(None)),
        });
        if let Some(operation) = state.global.applied_stop_operation()? {
            state.expect_global_stop(operation);
        } else {
            state.hydrate_persistent_leases();
        }
        let receive = state.clone();
        let read_receipt = state.clone();
        let ingest = state.clone();
        let recording_lifecycle = state.lifecycle.clone();
        let transfers = Arc::new(
            TransferStore::new(
                writer,
                reader,
                sources.clone(),
                Arc::new(move |manifest| receive.permits_manifest(manifest)),
            )
            .with_receipt_gate(Arc::new(move |manifest| {
                read_receipt.permits_receipt(manifest)
            }))
            .with_recording_gate(Arc::new(move |source| {
                recording_lifecycle.allows_binary(source)
            }))
            .with_verified_ingest(Arc::new(move |manifest, record, permit, commit| {
                ingest.bind_ingest(manifest, record, permit, commit)
            })),
        );
        let work_view = work::provider(state.clone(), sources.clone(), tasks);
        let processing = audio
            .map(|services| {
                processing::PhoneAudioWorker::start(
                    state.clone(),
                    sources,
                    transfers.clone(),
                    services,
                )
            })
            .transpose()?;
        Ok(Self {
            state,
            transfers,
            boot_id: BootId::new(),
            host: Mutex::new(None),
            lan_discovery: Mutex::new(None),
            processing,
            work_view,
            timeline: None,
            mobile_companion: Mutex::new(None),
            perception: std::sync::OnceLock::new(),
        })
    }

    pub(crate) fn set_perception(&self, perception: Arc<crate::perception_policy::PerceptionStore>) {
        let _ = self.perception.set(perception);
    }

    pub(crate) fn with_timeline(
        mut self,
        sources: Arc<SourceStore>,
        timeline: Arc<crate::timeline::TimelineService>,
        outcomes: Arc<memoweave_understanding::outcomes::OutcomeStore>,
        imports: Arc<crate::desktop_import_activity::ImportActivities>,
    ) -> Self {
        self.timeline = Some(work::timeline_provider(self.state.clone(), sources, timeline, outcomes, imports));
        self
    }

    pub(crate) fn set_state_changed(&self, callback: Arc<dyn Fn() + Send + Sync>) {
        if let Ok(mut slot) = self.state.state_changed.lock() {
            *slot = Some(callback);
        }
    }

    pub(crate) fn set_mobile_companion(&self, provider: Arc<dyn MobileCompanionProvider>) {
        if let Ok(mut slot) = self.mobile_companion.lock() {
            *slot = Some(provider);
        }
    }

    pub(crate) fn set_active_receipt_ttl(&self, ttl: Duration) {
        let ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
        self.state.active_receipt_ttl_ms.store(ms, Ordering::Release);
    }

    pub fn has_paired_devices(&self) -> bool {
        self.state
            .trust
            .paired_devices()
            .is_ok_and(|devices| !devices.is_empty())
    }

    pub fn source_status(&self) -> Result<SourceStatus, UiError> {
        let global_blocked = self.state.global.blocked();
        let (listener_active, pending_approval) = {
            let host = self.host.lock().map_err(|_| unavailable())?;
            let listening = host.is_some();
            let pending = match host.as_ref() {
                Some(host) if !global_blocked => host
                    .pending_approval()
                    .map_err(trust_error)?
                    .is_some(),
                _ => false,
            };
            (listening, pending)
        };
        let paired = self.state.trust.paired_devices().map_err(trust_error)?;

        if global_blocked {
            let (state, detail) = if paired.is_empty() {
                (Readiness::NotReady, "尚未配置")
            } else {
                let confirmed = self
                    .state
                    .global
                    .applied_stop_operation()
                    .ok()
                    .flatten()
                    .is_some_and(|op| self.observed_global_stop(op).is_some());
                if confirmed {
                    (Readiness::NotReady, "已确认手机停采")
                } else {
                    (Readiness::WaitingAck, "已急停 · 等待手机确认")
                }
            };
            return Ok(SourceStatus {
                id: "phone".into(),
                label: "手机".into(),
                state,
                detail: detail.into(),
            });
        }

        if self.state.admission.capture_paused() {
            let (pause_included, pause_confirmed) = self.capture_pause_status()?;
            let (state, detail) = if paired.is_empty() {
                if pending_approval {
                    (Readiness::NotReady, "待批准配对")
                } else if listener_active {
                    (Readiness::NotReady, "局域网监听中 · 等待配对")
                } else {
                    (Readiness::NotReady, "尚未配置")
                }
            } else if pause_included {
                if pause_confirmed.is_some() {
                    (Readiness::Paused, "已配对 · 授权已暂停")
                } else {
                    (Readiness::WaitingAck, "已暂停 · 等待手机停采回执")
                }
            } else {
                (Readiness::NotReady, "已配对 · 未授权采集")
            };
            return Ok(SourceStatus {
                id: "phone".into(),
                label: "手机".into(),
                state,
                detail: detail.into(),
            });
        }

        if paired.is_empty() {
            let detail = if pending_approval {
                "待批准配对"
            } else if listener_active {
                "局域网监听中 · 等待配对"
            } else {
                "尚未配置"
            };
            return Ok(SourceStatus {
                id: "phone".into(),
                label: "手机".into(),
                state: Readiness::NotReady,
                detail: detail.into(),
            });
        }

        let context = self.state.context().ok();
        let leases: Vec<Option<TimeMark>> = paired
            .iter()
            .map(|device| {
                context.as_ref().and_then(|(epochs, stop)| {
                    stop.is_none()
                        .then(|| {
                            self.state
                                .active_until(device.device_id, device.generation, epochs)
                        })
                        .flatten()
                })
            })
            .collect();

        let receipts = self.state.receipts.lock().map_err(|_| unavailable())?;
        let now_instant = Instant::now();
        let mut any_recording = false;
        let mut any_unavailable = false;
        let mut any_authorized_synced = false;
        let mut any_authorized_waiting = false;
        let mut any_revoking_active = false;
        let mut any_paused_receipt = false;

        for (device, capture_until) in paired.iter().zip(leases.iter()) {
            let latest = receipts
                .get(&device.device_id.to_string())
                .filter(|proof| proof.trust_generation == device.generation);
            let observed = latest.map(|proof| {
                if capture_until.is_some() {
                    self.state.effective_observed(proof, now_instant)
                } else {
                    proof.observation.observed.as_str()
                }
            });
            let matches_current = latest.is_some_and(|proof| {
                listener_active
                    && context.as_ref().is_some_and(|(epochs, stop)| {
                        proof.version.epochs == *epochs
                            && proof.restriction == *stop
                            && proof.active_until == capture_until.as_ref().map(|mark| mark.utc)
                    })
            });

            if capture_until.is_some() {
                match observed {
                    Some("active") if listener_active => any_recording = true,
                    Some("unavailable") if matches_current => any_unavailable = true,
                    _ if matches_current => any_authorized_synced = true,
                    _ => any_authorized_waiting = true,
                }
            } else if observed == Some("active") && listener_active {
                any_revoking_active = true;
            } else if matches!(observed, Some("paused") | Some("active")) {
                any_paused_receipt = true;
            }
        }
        drop(receipts);

        let policy_audio = self.perception.get().map(|p| {
            crate::perception_policy::evaluate_schedule(
                &p.policy(),
                chrono::Local::now(),
                crate::perception_policy::PerceptionChannel::Audio,
            )
        });
        let (state, detail) = if let Some(ev) = &policy_audio
            && ev.reason == "snoozed"
            && (any_recording || any_authorized_synced || any_authorized_waiting)
        {
            (Readiness::Paused, "手机今日已暂停")
        } else if let Some(ev) = &policy_audio
            && !ev.active
            && (any_recording || any_authorized_synced || any_authorized_waiting)
        {
            (Readiness::Paused, "手机休眠中（非感知时段）")
        } else if any_recording {
            (Readiness::Ready, "手机收音中")
        } else if any_unavailable {
            (Readiness::Failed, "手机麦克风不可用")
        } else if any_authorized_synced {
            (Readiness::WaitingAck, "已授权 · 手机待机")
        } else if any_authorized_waiting {
            if listener_active {
                (Readiness::WaitingAck, "已授权 · 等待手机同步")
            } else {
                (Readiness::WaitingAck, "已授权 · 请开启局域网监听")
            }
        } else if any_revoking_active {
            (Readiness::WaitingAck, "授权已暂停 · 等待手机停采确认")
        } else if pending_approval {
            (Readiness::NotReady, "待批准配对")
        } else if any_paused_receipt {
            (Readiness::NotReady, "已配对 · 授权已暂停")
        } else {
            (Readiness::NotReady, "已配对 · 未授权采集")
        };

        Ok(SourceStatus {
            id: "phone".into(),
            label: "手机".into(),
            state,
            detail: detail.into(),
        })
    }

    pub fn settings(&self) -> Result<DesktopView, UiError> {
        let host = self.host.lock().map_err(|_| unavailable())?;
        let paired = self.state.trust.paired_devices().map_err(trust_error)?;
        let context = self.state.context().ok();
        let receipts = self.state.receipts.lock().map_err(|_| unavailable())?;
        let now_instant = Instant::now();
        let settings = PhoneSyncSettings {
            listener: host.as_ref().map(|h| h.address().to_string()),
            suggested_listener: detect_local_lan_address(),
            certificate_sha256: host.as_ref().map(PrimaryHost::certificate_sha256),
            can_pair: host.is_some() && !self.state.global.blocked(),
            can_grant_capture: self.state.admission.capture_allowed()
                && self
                    .state
                    .profile
                    .memory_allowed(memoweave_policy::Stage::Persist),
            policy_revision: context.as_ref().map(|(epochs, _)| epochs.policy),
            pending_approval: match host.as_ref() {
                Some(host) if !self.state.global.blocked() => host
                    .pending_approval()
                    .map_err(trust_error)?
                    .map(|p| PhonePairApproval {
                        request: p.request,
                        device: p.device,
                        public_key_sha256: p.public_key_sha256,
                    }),
                _ => None,
            },
            devices: paired
                .into_iter()
                .map(|device| {
                    let capture_until = context.as_ref().and_then(|(epochs, stop)| {
                        stop.is_none()
                            .then(|| {
                                self.state
                                    .active_until(device.device_id, device.generation, epochs)
                            })
                            .flatten()
                    });
                    let (stored_sources, processed_sources) = self
                        .transfers
                        .device_counts(device.device_id)
                        .map_err(|_| unavailable())?;
                    let persistent_sync = capture_until.is_some()
                        && self
                            .state
                            .is_persistent_leased(device.device_id, device.generation);
                    Ok(PhoneSyncDevice {
                        device: device.device_id,
                        generation: device.generation,
                        public_key_sha256: device.public_key_sha256,
                        stored_sources,
                        processed_sources,
                        confirmed_purge_batches: self
                            .state
                            .purges
                            .confirmed_count(device.device_id, device.generation)
                            .map_err(|_| unavailable())?,
                        latest_control: receipts
                            .get(&device.device_id.to_string())
                            .filter(|proof| proof.trust_generation == device.generation)
                            .map(|proof| {
                                let observed = if capture_until.is_some() {
                                    self.state
                                        .effective_observed(proof, now_instant)
                                        .to_owned()
                                } else {
                                    proof.observation.observed.clone()
                                };
                                PhoneControlObservation {
                                    observed,
                                    matches_current: host.is_some()
                                        && context.as_ref().is_some_and(|(epochs, stop)| {
                                            proof.version.epochs == *epochs
                                                && proof.restriction == *stop
                                                && proof.active_until
                                                    == capture_until
                                                        .as_ref()
                                                        .map(|deadline: &TimeMark| deadline.utc)
                                        }),
                                    ..proof.observation.clone()
                                }
                            }),
                        capture_until,
                        persistent_sync,
                    })
                })
                .collect::<Result<Vec<_>, UiError>>()?,
        };
        Ok(DesktopView::PhoneSyncSettings { settings })
    }

    pub fn start(&self, address: &str) -> Result<DesktopView, UiError> {
        let address: SocketAddr = address
            .parse()
            .map_err(|_| error("phone_address_invalid", "请输入本机 IP 地址和端口。"))?;
        let mut host = self.host.lock().map_err(|_| unavailable())?;
        if let Some(existing) = host.as_ref() {
            let bound = existing.address();
            if bound == address || (address.port() == 0 && bound.ip() == address.ip()) {
                let bound_str = bound.to_string();
                drop(host);
                save_listener_pref(&self.state.profile, true, Some(bound_str));
                return self.settings();
            }
            return Err(error(
                "phone_listener_running",
                "手机同步已在监听。停止监听后可更换地址。",
            ));
        }
        let profile = &self.state.profile;
        let writer = profile
            .storage()
            .module_writer("SYN")
            .map_err(|_| unavailable())?;
        let identity = Arc::new(
            HostIdentity::load_or_create(&writer, &profile.storage().read_view())
                .map_err(trust_error)?,
        );
        let provider = self.state.clone();
        let session = Arc::new(PrimarySession {
            device_id: profile.identity().device,
            boot_id: self.boot_id,
            certificate_sha256: identity.fingerprint(),
            controls: Arc::new(move |device| {
                let (epochs, stop) = provider.context()?;
                provider.resolve(device, epochs, stop)
            }),
            transfers: self.transfers.clone(),
            work_view: Some(self.work_view.clone()),
            timeline: self.timeline.clone(),
            mobile_companion: self
                .mobile_companion
                .lock()
                .ok()
                .and_then(|slot| slot.clone()),
        });
        let observer = self.state.clone();
        let on_paired_state = self.state.clone();
        let cert_der_b64 = URL_SAFE_NO_PAD.encode(identity.certificate());
        let cert_sha256 = identity.fingerprint();
        let started = PrimaryHost::start_auto_approve(
            address,
            identity,
            self.state.trust.clone(),
            session,
            Arc::new(|| true),
            Arc::new(move |receipt| observer.observe(receipt)),
            Some(Arc::new(move |device, generation| {
                if on_paired_state.auto_grant_persistent_capture(device, generation) {
                    save_listener_pref(&on_paired_state.profile, true, None);
                }
                on_paired_state.notify_state_changed();
            })),
        )
        .map_err(trust_error)?;
        let bound_addr = started.address().to_string();
        let sync_port = started.address().port();
        let pairing_probe = started.pairing_active_probe();
        let host_device_id = profile.identity().device.to_string();
        *host = Some(started);
        drop(host);
        save_listener_pref(&self.state.profile, true, Some(bound_addr));
        self.state.hydrate_persistent_leases();
        if let Ok(mut disc) = self.lan_discovery.lock() {
            let info = LanDiscoveryInfo::with_default_features(
                host_device_id,
                local_host_name(),
                sync_port,
            )
            .with_certificate(cert_der_b64, cert_sha256)
            .with_pairing_active_provider(pairing_probe);
            *disc = LanDiscoveryResponder::try_start(info);
        }
        self.settings()
    }

    /// Best-effort auto-start on Desktop startup when listener auto-start is enabled
    /// or an upgraded profile has a persistently paired phone. Never fails startup.
    pub(crate) fn try_auto_start(&self) {
        if self.state.global.blocked()
            || !self
                .state
                .profile
                .memory_allowed(memoweave_policy::Stage::Persist)
            || self.listening()
        {
            return;
        }
        let pref = load_listener_pref(&self.state.profile);
        let any_persistent = self
            .state
            .trust
            .paired_devices()
            .ok()
            .is_some_and(|paired| {
                paired
                    .iter()
                    .any(|dev| self.state.is_persistent_leased(dev.device_id, dev.generation))
            });
        let should_start = match &pref {
            Some(p) => p.auto_start,
            None => any_persistent,
        };
        if !should_start {
            return;
        }
        let mut candidates: Vec<String> = Vec::new();
        let mut push_unique = |addr: String| {
            if !candidates.contains(&addr) {
                candidates.push(addr);
            }
        };
        if let Some(preferred) = pref
            .as_ref()
            .and_then(|p| p.preferred_address.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            push_unique(preferred.to_owned());
            if let Ok(sock) = preferred.parse::<SocketAddr>()
                && sock.port() != 0
                && sock.ip().is_loopback()
            {
                push_unique(format!("{}:0", sock.ip()));
            }
        }
        if let Some(detected) = detect_local_lan_address() {
            if let Ok(sock) = detected.parse::<SocketAddr>() {
                push_unique(detected);
                push_unique(format!("{}:0", sock.ip()));
            } else {
                push_unique(detected);
            }
        }
        for candidate in candidates {
            if self.start(&candidate).is_ok() {
                break;
            }
        }
    }

    pub(crate) fn listening(&self) -> bool {
        self.host.try_lock().map_or(true, |host| host.is_some())
    }

    /// Explicit user stop (`StopPhoneSync`): persists `auto_start = false` before closing.
    pub fn stop_by_user(&self) {
        save_listener_pref(&self.state.profile, false, None);
        self.close();
    }

    pub fn close(&self) {
        if let Ok(mut disc) = self.lan_discovery.lock()
            && let Some(responder) = disc.take()
        {
            responder.stop();
            drop(responder);
        }
        if let Ok(mut host) = self.host.lock()
            && let Some(active) = host.take()
        {
            active.stop();
            drop(active);
        }
    }

    pub fn stop_processing(&self) {
        if let Some(processor) = &self.processing {
            processor.stop();
        }
    }

    pub fn expect_global_stop(&self, operation: RunId) {
        self.state.expect_global_stop(operation);
    }

    pub fn observed_global_stop(&self, operation: RunId) -> Option<Option<u64>> {
        self.state
            .global_stop
            .try_lock()
            .ok()?
            .as_ref()?
            .observed(operation)
    }

    pub fn expect_capture_pause(&self) {
        let Ok(paired) = self.state.trust.paired_devices() else {
            return;
        };
        let Ok(leases) = self.state.leases.lock() else {
            return;
        };
        let at = chrono::Utc::now();
        let enrolled: Vec<_> = paired
            .into_iter()
            .filter(|device| {
                leases
                    .get(&device.device_id.to_string())
                    .is_some_and(|lease| lease.generation == device.generation && lease.until > at)
            })
            .map(|device| (device.device_id, device.generation))
            .collect();
        drop(leases);
        if let Ok(mut pause) = self.state.capture_pause.lock()
            && !self.state.global.blocked()
        {
            *pause = Some(PhoneStopCohort::new(RunId::new(), enrolled));
        }
    }

    pub fn capture_pause_status(&self) -> Result<(bool, Option<Option<u64>>), UiError> {
        let pause = self.state.capture_pause.lock().map_err(|_| unavailable())?;
        Ok(pause.as_ref().map_or((false, None), |cohort| {
            (cohort.has_targets(), cohort.observed(cohort.operation))
        }))
    }

    pub fn finish_capture_pause(&self) -> Result<(), UiError> {
        let paused = self
            .state
            .capture_pause
            .lock()
            .map_err(|_| unavailable())?
            .take();
        let at = chrono::Utc::now();
        let mut leases = self.state.leases.lock().map_err(|_| unavailable())?;
        let mut dropped = Vec::new();
        leases.retain(|device, lease| {
            let keep = lease.until > at
                && paused
                    .as_ref()
                    .is_some_and(|cohort| cohort.confirmed_generation(device, lease.generation));
            if !keep {
                dropped.push(device.clone());
            }
            keep
        });
        drop(leases);
        if !dropped.is_empty()
            && let Ok(mut paused_devs) = self.state.paused_devices.lock()
        {
            for d in dropped {
                paused_devs.insert(d);
            }
        }
        Ok(())
    }

    pub fn cancel_pairing(&self) {
        if let Ok(host) = self.host.lock()
            && let Some(host) = host.as_ref()
        {
            host.cancel_pairing();
        }
    }

    pub fn restrict_capture(&self) {
        if let Ok(mut leases) = self.state.leases.lock() {
            if let Ok(mut paused_devs) = self.state.paused_devices.lock() {
                for key in leases.keys() {
                    paused_devs.insert(key.clone());
                }
            }
            leases.clear();
        }
        if let Ok(paired) = self.state.trust.paired_devices()
            && let Ok(mut paused_devs) = self.state.paused_devices.lock()
        {
            for dev in paired {
                paused_devs.insert(dev.device_id.to_string());
            }
        }
        if let Ok(mut capture) = self.state.capture_pause.lock() {
            *capture = None;
        }
    }

    pub fn attach_capture(
        &self,
        device: DeviceId,
        generation: u64,
        policy: u64,
        minutes: u32,
        persistent: bool,
    ) -> Result<DesktopView, UiError> {
        self.state
            .grant_capture(device, generation, policy, minutes, persistent)?;
        if persistent || minutes == 0 {
            let active_addr = self
                .host
                .lock()
                .ok()
                .and_then(|h| h.as_ref().map(|active| active.address().to_string()));
            save_listener_pref(&self.state.profile, true, active_addr);
        }
        self.state.notify_state_changed();
        self.settings()
    }

    pub fn pause_capture(&self, device: DeviceId, generation: u64) -> Result<DesktopView, UiError> {
        let command = self.state.capture_edits.lock().map_err(|_| unavailable())?;
        let mut leases = self.state.leases.lock().map_err(|_| unavailable())?;
        self.state
            .trust
            .check(device, generation)
            .map_err(trust_error)?;
        let key = device.to_string();
        leases.remove(&key);
        drop(leases);
        if let Ok(mut paused_devs) = self.state.paused_devices.lock() {
            paused_devs.insert(key);
        }
        self.state.revoke_persistent_perception_grant(device);
        drop(command);
        self.state.notify_state_changed();
        self.settings()
    }

    pub fn create_code(&self) -> Result<DesktopView, UiError> {
        let host = self.host.lock().map_err(|_| unavailable())?;
        if self.state.global.blocked() {
            return Err(trust_error(TrustError::Rejected));
        }
        let mut grant = host
            .as_ref()
            .ok_or_else(unavailable)?
            .issue_pairing()
            .map_err(trust_error)?;
        let code = serde_json::to_string(&grant);
        let short_code = grant.short_code.clone();
        grant.token.zeroize();
        grant.short_code.zeroize();
        Ok(DesktopView::PhonePairCode {
            pairing: PhonePairCode {
                code: code.map_err(|_| unavailable())?,
                short_code,
                expires_in_seconds: grant.expires_in_seconds,
            },
        })
    }

    pub fn decide(&self, request: RunId, approved: bool) -> Result<DesktopView, UiError> {
        let host = self.host.lock().map_err(|_| unavailable())?;
        if self.state.global.blocked() {
            return Err(trust_error(TrustError::Rejected));
        }
        host.as_ref()
            .ok_or_else(unavailable)?
            .decide_pairing(request, approved)
            .map_err(trust_error)?;
        drop(host);
        self.settings()
    }

    pub fn revoke(
        &self,
        device: DeviceId,
        expected_generation: u64,
    ) -> Result<DesktopView, UiError> {
        self.state
            .trust
            .revoke_at(device, expected_generation)
            .map_err(trust_error)?;
        let key = device.to_string();
        if let Ok(mut leases) = self.state.leases.lock() {
            leases.remove(&key);
        }
        if let Ok(mut paused) = self.state.paused_devices.lock() {
            paused.remove(&key);
        }
        self.state.revoke_persistent_perception_grant(device);
        self.settings()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop_root::DesktopRoot;
    use memoweave_desktop::{DesktopAction, DesktopCore, IpcRequest};
    use memoweave_sync::{
        pairing::PairingQr,
        transport::{PhoneChannel, PhoneIdentity},
    };

    fn ask(root: &DesktopRoot, action: DesktopAction) -> Result<DesktopView, UiError> {
        root.handle(&IpcRequest {
            schema_version: 1,
            request_id: RunId::new(),
            action,
        })
    }

    fn phone_settings(root: &DesktopRoot) -> PhoneSyncSettings {
        let DesktopView::PhoneSyncSettings { settings } =
            ask(root, DesktopAction::GetPhoneSyncSettings {}).unwrap()
        else {
            panic!("expected PhoneSyncSettings");
        };
        settings
    }

    #[test]
    fn fn_p1_1_persistent_phone_sync_auto_starts_listener_on_cold_restart_and_respects_stop() {
        let dir = tempfile::tempdir().unwrap();
        let profile_dir = dir.path().join("profile");

        let root = DesktopRoot::open(&profile_dir, None).unwrap();
        let policy = root.profile().policy().snapshot().unwrap().epochs.policy;
        ask(
            &root,
            DesktopAction::SetMemorySettings {
                enabled: true,
                expected_policy: policy,
            },
        )
        .unwrap();

        // 1. Fresh profile starts with listener off.
        assert!(phone_settings(&root).listener.is_none());

        // 2. Start listener and pair a phone (auto-grants persistent sync).
        let started = match ask(
            &root,
            DesktopAction::StartPhoneSync {
                address: "127.0.0.1:0".into(),
            },
        )
        .unwrap()
        {
            DesktopView::PhoneSyncSettings { settings } => settings,
            _ => panic!("expected PhoneSyncSettings"),
        };
        let initial_addr = started.listener.clone().expect("listener bound");

        let DesktopView::PhonePairCode { pairing } =
            ask(&root, DesktopAction::CreatePhonePairCode {}).unwrap()
        else {
            panic!("expected pair code");
        };
        let grant: PairingQr = serde_json::from_str(&pairing.code).unwrap();
        let phone_id = DeviceId::new();
        let phone = PhoneIdentity::generate(phone_id);
        let cert_der = URL_SAFE_NO_PAD.decode(&grant.certificate_der).unwrap();
        let _ch = PhoneChannel::connect(
            grant.endpoint.parse().unwrap(),
            &cert_der,
            &grant.certificate_sha256,
            &phone,
            Some(&grant.short_code),
        )
        .unwrap();
        drop(_ch);

        // Wait briefly for on_paired callback to hydrate persistent sync.
        let deadline = Instant::now() + Duration::from_secs(5);
        let paired_settings = loop {
            let s = phone_settings(&root);
            if s.devices.iter().any(|d| d.device == phone_id && d.persistent_sync) {
                break s;
            }
            assert!(Instant::now() < deadline, "paired phone did not become persistent");
            std::thread::sleep(Duration::from_millis(15));
        };
        assert_eq!(paired_settings.listener.as_deref(), Some(initial_addr.as_str()));

        // 3. Cold restart WITHOUT calling StopPhoneSync -> listener MUST auto-start!
        drop(root);
        let root2 = DesktopRoot::open(&profile_dir, None).unwrap();
        let after_restart = phone_settings(&root2);
        let auto_listener = after_restart
            .listener
            .clone()
            .expect("FN P1-1: cold restart with persistent phone sync must auto-start listener");
        assert!(after_restart.devices.iter().any(|d| d.device == phone_id && d.persistent_sync));
        // Verify phone can actually connect over TLS to the auto-started listener!
        let ch2 = PhoneChannel::connect(
            auto_listener.parse().unwrap(),
            &cert_der,
            &grant.certificate_sha256,
            &phone,
            None,
        )
        .expect("paired phone must connect directly to auto-started listener");
        drop(ch2);

        // 4. Explicit StopPhoneSync saves auto_start = false -> next cold restart stays stopped!
        let stopped = match ask(&root2, DesktopAction::StopPhoneSync {}).unwrap() {
            DesktopView::PhoneSyncSettings { settings } => settings,
            _ => panic!("expected PhoneSyncSettings"),
        };
        assert!(stopped.listener.is_none());
        drop(root2);

        let root3 = DesktopRoot::open(&profile_dir, None).unwrap();
        assert!(
            phone_settings(&root3).listener.is_none(),
            "explicit StopPhoneSync must disable auto-start until re-enabled"
        );

        // 5. GrantPhoneCapture with persistent=true re-enables auto_start -> cold restart auto-starts!
        let s3 = phone_settings(&root3);
        let generation = s3.devices[0].generation;
        let pol = s3.policy_revision.unwrap();
        ask(
            &root3,
            DesktopAction::GrantPhoneCapture {
                device: phone_id,
                expected_generation: generation,
                expected_policy: pol,
                minutes: 0,
                persistent: Some(true),
            },
        )
        .unwrap();
        drop(root3);

        let root4 = DesktopRoot::open(&profile_dir, None).unwrap();
        assert!(
            phone_settings(&root4).listener.is_some(),
            "granting persistent phone capture must re-enable listener auto-start on cold restart"
        );

        // 6. Stale unbindable preferred_address (e.g. IP changed after reboot) must NEVER fail startup!
        save_listener_pref(
            root4.profile(),
            true,
            Some("203.0.113.99:37277".into()),
        );
        drop(root4);
        let root5 = DesktopRoot::open(&profile_dir, None)
            .expect("stale unbindable preferred_address must never fail DesktopRoot::open");
        let _ = phone_settings(&root5);
    }
}
