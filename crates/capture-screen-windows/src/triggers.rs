//! Stores one pending frame. Health samples and business changes are distinct.
use crate::{
    visibility::{FrameAdmission, FramePermit},
    *,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

pub struct PendingFrame {
    pub permit: FramePermit,
    pub bytes: Zeroizing<Vec<u8>>,
    pub content_hash: String,
}
#[derive(Default)]
pub struct LatestFrameSlot {
    pending: Option<PendingFrame>,
    last_parsed: Option<(FramePermit, String)>,
    pub health_samples: u64,
    pub coalesced_frames: u64,
}
impl LatestFrameSlot {
    pub fn offer(
        &mut self,
        admission: &FrameAdmission,
        permit: FramePermit,
        bytes: &[u8],
    ) -> Result<bool, ScreenError> {
        if bytes.is_empty() || bytes.len() > 6 << 20 {
            return Err(ScreenError::Invalid);
        }
        if !admission.eligible(&permit) {
            return Err(ScreenError::Revoked);
        }
        let hash = format!("{:x}", Sha256::digest(bytes));
        self.offer_with_fingerprint(admission, permit, bytes, hash)
    }
    pub fn offer_with_fingerprint(
        &mut self,
        admission: &FrameAdmission,
        permit: FramePermit,
        bytes: &[u8],
        hash: String,
    ) -> Result<bool, ScreenError> {
        if bytes.is_empty()
            || bytes.len() > 6 << 20
            || hash.len() != 64
            || !hash.bytes().all(|x| x.is_ascii_hexdigit())
        {
            return Err(ScreenError::Invalid);
        }
        admission.with_live(&permit, || {
            self.health_samples += 1;
            if self
                .last_parsed
                .as_ref()
                .is_some_and(|(previous, last)| *previous == permit && *last == hash)
            {
                // A change followed by undo cancels the superseded pending frame.
                if self.pending.take().is_some() {
                    self.coalesced_frames += 1
                }
                return false;
            }
            if self
                .pending
                .as_ref()
                .is_some_and(|x| x.permit == permit && x.content_hash == hash)
            {
                return false;
            }
            if self.pending.is_some() {
                self.coalesced_frames += 1
            }
            self.pending = Some(PendingFrame {
                permit: permit.clone(),
                bytes: Zeroizing::new(bytes.to_vec()),
                content_hash: hash,
            });
            true
        })
    }
    pub fn take(&mut self, admission: &FrameAdmission) -> Option<PendingFrame> {
        let frame = self.pending.take()?;
        admission.eligible(&frame.permit).then_some(frame)
    }
    pub fn parsed(
        &mut self,
        admission: &FrameAdmission,
        frame: &PendingFrame,
    ) -> Result<(), ScreenError> {
        admission.with_live(&frame.permit, || {
            self.last_parsed = Some((frame.permit.clone(), frame.content_hash.clone()));
        })
    }
    pub fn stop(&mut self) {
        self.pending = None;
        self.last_parsed = None;
    }
    pub fn pending_bytes(&self) -> usize {
        self.pending.as_ref().map_or(0, |x| x.bytes.len())
    }
}

/// A configured clock/status area can be excluded from semantic comparison.
/// The raw image remains intact in its independently authorized source.
pub fn content_pixel_hash(
    rgba: &[u8],
    width: u32,
    height: u32,
    noise_regions: &[PixelRect],
) -> Result<String, ScreenError> {
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) > 16_000_000
        || rgba.len() != width as usize * height as usize * 4
        || noise_regions.len() > 32
    {
        return Err(ScreenError::Invalid);
    }
    let area = PixelRect {
        left: 0,
        top: 0,
        width,
        height,
    };
    if noise_regions.iter().any(|r| !area.contains(r)) {
        return Err(ScreenError::Invalid);
    }
    let mut hash = Sha256::new();
    hash.update(width.to_le_bytes());
    hash.update(height.to_le_bytes());
    hash.update((noise_regions.len() as u32).to_le_bytes());
    for r in noise_regions {
        hash.update(r.left.to_le_bytes());
        hash.update(r.top.to_le_bytes());
        hash.update(r.width.to_le_bytes());
        hash.update(r.height.to_le_bytes());
    }
    for (y, row) in rgba.chunks_exact(width as usize * 4).enumerate() {
        let mut ignored: Vec<(usize, usize)> = noise_regions
            .iter()
            .filter(|r| y >= r.top as usize && y < r.top as usize + r.height as usize)
            .map(|r| (r.left as usize, (r.left as usize + r.width as usize)))
            .collect();
        ignored.sort_unstable();
        let mut offset = 0;
        for (left, right) in ignored {
            if left > offset {
                hash.update(&row[offset * 4..left * 4]);
            }
            offset = offset.max(right);
        }
        if offset < width as usize {
            hash.update(&row[offset * 4..]);
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
