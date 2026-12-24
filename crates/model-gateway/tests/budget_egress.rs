use memoweave_domain::*;
use memoweave_model_gateway::{budget::*, egress::*};
use memoweave_policy::*;
use memoweave_storage::{DatabaseKey, MigrationRegistry, ProfileKey, Storage};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

fn price() -> Price {
    Price {
        version: "test-token-v1".into(),
        unit: BudgetUnit::Tokens,
        input_micro_per_million: None,
        output_micro_per_million: None,
    }
}
fn epochs() -> Epochs {
    Epochs {
        policy: 1,
        deletion: 1,
    }
}
fn open(path: &std::path::Path) -> (Storage, Arc<PolicyService>, Arc<BudgetLedger>) {
    let mut registry = MigrationRegistry::default();
    registry
        .register(memoweave_model_gateway::budget::migration())
        .unwrap();
    registry.register(memoweave_policy::migration()).unwrap();
    registry.register(journal_migration()).unwrap();
    let db = Storage::open(
        path.join("main.db"),
        DatabaseKey::from_bytes([31; 32]),
        &registry,
    )
    .unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(31), [31; 32]);
    let policy = Arc::new(
        PolicyService::open(
            db.module_writer("POL").unwrap(),
            db.read_view(),
            key.protected_document(path.join("policy.mwd"), "POL-intents")
                .unwrap(),
        )
        .unwrap(),
    );
    let ledger = Arc::new(BudgetLedger::new(
        db.module_writer("MDL").unwrap(),
        db.read_view(),
    ));
    (db, policy, ledger)
}
fn resource() -> Resource {
    Resource {
        channel: Channel::Window,
        id: "public-test-window".into(),
    }
}
fn agent() -> Resource {
    Resource {
        channel: Channel::Agent,
        id: "local-codex-harness".into(),
    }
}
fn grants() -> Vec<Grant> {
    [Permission::Memory, Permission::Execution, Permission::Cloud]
        .into_iter()
        .map(|permission| Grant {
            id: GrantId::new(),
            permission,
            resources: BTreeSet::from([resource(), agent()]),
            purposes: BTreeSet::from(["report".into()]),
            use_scope: UseScope::LongTerm,
            external_providers: BTreeSet::from(["test-codex".into()]),
            expires_at: None,
            revoked: false,
        })
        .collect()
}
fn request() -> EgressRequest {
    EgressRequest {
        operation_id: JobId::new(),
        run_id: RunId::new(),
        purpose: "report".into(),
        scope: UseScope::LongTerm,
        instructions: "Make a draft from the supplied public test excerpt.".into(),
        sources: vec![EgressSlice {
            source: SourceRef {
                device_id: DeviceId::new(),
                stream_id: StreamId::new(),
                sequence: 1,
            },
            revision: RevisionRef {
                entity_id: EntityId::new(),
                revision_id: RevisionId::new(),
                number: 1,
            },
            resource: resource(),
            artifact_id: "test-exact-unit:0..12".into(),
            text: "TEST_ONLY_PUBLIC_EXCERPT 42".into(),
        }],
        max_output_tokens: 100,
    }
}
struct TestTransport {
    calls: Arc<AtomicUsize>,
    mode: u8,
    revoke: Option<Arc<PolicyService>>,
}
impl EgressTransport for TestTransport {
    fn provider_id(&self) -> &str {
        "test-codex"
    }
    fn send_checked(&self, _: &EgressRequest, live: &dyn Fn() -> bool) -> TransportOutcome {
        if let Some(p) = &self.revoke {
            let e = p.cache_stamp().unwrap().epochs.policy;
            p.replace_grants(e, vec![], "test-cut-before-wire").unwrap();
        }
        if !live() {
            return TransportOutcome::NotSent;
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            0 => TransportOutcome::Sent {
                output: "test draft".into(),
                usage: Some(Usage {
                    input_tokens: 20,
                    output_tokens: 3,
                }),
            },
            1 => TransportOutcome::Sent {
                output: "test estimated draft".into(),
                usage: None,
            },
            _ => TransportOutcome::Unknown,
        }
    }
}
fn gateway(
    policy: Arc<PolicyService>,
    ledger: Arc<BudgetLedger>,
    calls: Arc<AtomicUsize>,
    mode: u8,
    enabled: bool,
    revoke: Option<Arc<PolicyService>>,
) -> EgressGateway {
    EgressGateway::new(
        policy,
        ledger,
        Arc::new(|s, _, _| s.text == "TEST_ONLY_PUBLIC_EXCERPT 42"),
        EgressConfig {
            enabled,
            provider_id: "test-codex".into(),
            agent_resource: agent(),
            account_id: "test-job-budget".into(),
            price: price(),
            protocol_token_reserve: 1024,
            instruction_templates: std::collections::BTreeMap::from([(
                "report".into(),
                "Make a draft from the supplied public test excerpt.".into(),
            )]),
        },
        Arc::new(TestTransport {
            calls,
            mode,
            revoke,
        }),
    )
    .unwrap()
}
#[test]
fn reservations_are_atomic_bounded_durable_and_unknown_usage_stays_estimated() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, policy, ledger) = open(tmp.path());
    ledger
        .configure("account", BudgetUnit::Tokens, 100, epochs())
        .unwrap();
    let quote = BudgetQuote {
        price: price(),
        input_tokens_estimate: 50,
        max_output_tokens: 10,
    };
    let id = JobId::new();
    let hash = format!("{:x}", Sha256::digest(b"test"));
    ledger
        .reserve(
            "account",
            id,
            &hash,
            &quote,
            &json!({"ids_only":true}),
            epochs(),
        )
        .unwrap();
    for _ in 0..10 {
        ledger
            .reserve(
                "account",
                id,
                &hash,
                &quote,
                &json!({"ids_only":true}),
                epochs(),
            )
            .unwrap();
    }
    assert_eq!(ledger.balance("account").unwrap().reserved, 60);
    assert!(matches!(
        ledger.reserve("account", JobId::new(), &hash, &quote, &json!({}), epochs()),
        Err(BudgetError::Exhausted)
    ));
    assert!(ledger.begin_send(id, epochs()).unwrap());
    assert!(!ledger.begin_send(id, epochs()).unwrap());
    drop(ledger);
    drop(policy);
    drop(db);
    let (db, _, ledger) = open(tmp.path());
    assert!(!ledger.begin_send(id, epochs()).unwrap());
    assert_eq!(ledger.balance("account").unwrap().reserved, 60);
    ledger.settle(id, None, false, epochs()).unwrap();
    ledger.settle(id, None, false, epochs()).unwrap();
    let balance = ledger.balance("account").unwrap();
    assert_eq!((balance.spent, balance.reserved), (60, 0));
    let estimated: i64 = db
        .read_view()
        .query(|c| {
            c.query_row(
                "SELECT estimated FROM mdl_budget_calls WHERE operation_id=?1",
                [id.to_string()],
                |r| r.get(0),
            )
        })
        .unwrap();
    assert_eq!(estimated, 1);
}
#[test]
fn concurrent_reservations_cannot_overdraw_and_actual_excess_is_recorded() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, _, ledger) = open(tmp.path());
    ledger
        .configure("account", BudgetUnit::Tokens, 100, epochs())
        .unwrap();
    let mut threads = vec![];
    for _ in 0..10 {
        let ledger = ledger.clone();
        threads.push(std::thread::spawn(move || {
            let id = JobId::new();
            let q = BudgetQuote {
                price: price(),
                input_tokens_estimate: 20,
                max_output_tokens: 10,
            };
            ledger
                .reserve("account", id, &"a".repeat(64), &q, &json!({}), epochs())
                .ok()
                .map(|_| id)
        }));
    }
    let ids: Vec<_> = threads
        .into_iter()
        .filter_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(ledger.balance("account").unwrap().reserved, 90);
    let id = ids[0];
    assert!(ledger.begin_send(id, epochs()).unwrap());
    ledger
        .settle(
            id,
            Some(Usage {
                input_tokens: 101,
                output_tokens: 1,
            }),
            false,
            epochs(),
        )
        .unwrap();
    assert_eq!(ledger.balance("account").unwrap().spent, 102);
    let q = BudgetQuote {
        price: price(),
        input_tokens_estimate: 1,
        max_output_tokens: 1,
    };
    assert!(matches!(
        ledger.reserve(
            "account",
            JobId::new(),
            &"b".repeat(64),
            &q,
            &json!({}),
            epochs()
        ),
        Err(BudgetError::Exhausted)
    ));
}
#[test]
fn currency_rounding_and_missing_prices_are_explicit() {
    let p = Price {
        version: "fictional-test-price".into(),
        unit: BudgetUnit::MicroCurrency {
            currency: "CNY".into(),
        },
        input_micro_per_million: Some(5_000_000),
        output_micro_per_million: Some(10_000_000),
    };
    assert_eq!(p.units(100, 20).unwrap(), 700);
    let mut missing = p.clone();
    missing.output_micro_per_million = None;
    assert!(missing.units(100, 20).is_err());
    let mut overflow = p;
    overflow.input_micro_per_million = Some(MAX_WIRE_INTEGER);
    assert!(overflow.units(MAX_WIRE_INTEGER, 1).is_err());
}
#[test]
fn disabled_ungranted_wrong_scope_and_unverified_excerpts_never_reach_transport() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, policy, ledger) = open(tmp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let disabled = gateway(
        policy.clone(),
        ledger.clone(),
        calls.clone(),
        0,
        false,
        None,
    );
    assert!(matches!(
        disabled.prepare(request()),
        Err(EgressError::Disabled)
    ));
    let g = gateway(policy.clone(), ledger.clone(), calls.clone(), 0, true, None);
    assert!(g.prepare(request()).is_err());
    policy.replace_grants(1, grants(), "grant-test").unwrap();
    let mut r = request();
    r.sources[0].text = "UNVERIFIED_BODY_MUST_NOT_LEAVE".into();
    assert!(g.prepare(r).is_err());
    let mut r = request();
    r.instructions = "UNTRACKED_BODY_MUST_NOT_LEAVE".into();
    assert!(g.prepare(r).is_err());
    let mut r = request();
    r.scope = UseScope::RunOnly {
        run_id: RunId::new(),
    };
    assert!(g.prepare(r).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
#[test]
fn revoked_queue_and_transport_boundary_regrant_and_cancel_cannot_send_old_work() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, policy, ledger) = open(tmp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let e = policy.replace_grants(1, grants(), "grant").unwrap();
    ledger
        .configure("test-job-budget", BudgetUnit::Tokens, 100_000, e.clone())
        .unwrap();
    let g = gateway(policy.clone(), ledger.clone(), calls.clone(), 0, true, None);
    let queued = g.prepare(request()).unwrap();
    let e = policy.replace_grants(e.policy, vec![], "revoke").unwrap();
    policy
        .replace_grants(e.policy, grants(), "regrant")
        .unwrap();
    assert!(matches!(
        g.send(queued, &AtomicBool::new(false)),
        Err(EgressError::Revoked)
    ));
    let queued = g.prepare(request()).unwrap();
    assert!(g.send(queued, &AtomicBool::new(true)).is_err());
    let cut = gateway(
        policy.clone(),
        ledger.clone(),
        calls.clone(),
        0,
        true,
        Some(policy),
    );
    assert!(
        cut.send(cut.prepare(request()).unwrap(), &AtomicBool::new(false))
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    let b = ledger.balance("test-job-budget").unwrap();
    assert_eq!((b.spent, b.reserved), (0, 0));
}
#[test]
fn budget_blocks_before_send_unknown_outcome_charges_and_audit_has_no_body() {
    let tmp = tempfile::tempdir().unwrap();
    let (db, policy, ledger) = open(tmp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let e = policy.replace_grants(1, grants(), "grant").unwrap();
    ledger
        .configure("test-job-budget", BudgetUnit::Tokens, 1, e.clone())
        .unwrap();
    let g = gateway(policy.clone(), ledger.clone(), calls.clone(), 0, true, None);
    assert!(matches!(
        g.send(g.prepare(request()).unwrap(), &AtomicBool::new(false)),
        Err(EgressError::Budget)
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // A separate budget is configured for the next gateway, never silently raised.
    ledger
        .configure("second", BudgetUnit::Tokens, 100_000, e)
        .unwrap();
    let transport = Arc::new(TestTransport {
        calls: calls.clone(),
        mode: 2,
        revoke: None,
    });
    let g = EgressGateway::new(
        policy,
        ledger.clone(),
        Arc::new(|_, _, _| true),
        EgressConfig {
            enabled: true,
            provider_id: "test-codex".into(),
            agent_resource: agent(),
            account_id: "second".into(),
            price: price(),
            protocol_token_reserve: 1024,
            instruction_templates: std::collections::BTreeMap::from([(
                "report".into(),
                "Make a draft from the supplied public test excerpt.".into(),
            )]),
        },
        transport,
    )
    .unwrap();
    let r = request();
    assert!(matches!(
        g.send(g.prepare(r.clone()).unwrap(), &AtomicBool::new(false)),
        Err(EgressError::UnknownOutcome)
    ));
    assert!(
        g.send(g.prepare(r).unwrap(), &AtomicBool::new(false))
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let balance = ledger.balance("second").unwrap();
    assert!(balance.spent > 0);
    assert_eq!(balance.reserved, 0);
    let rows: Vec<String> = db
        .read_view()
        .query(|c| c.query_map("SELECT audit_json FROM mdl_budget_calls", [], |r| r.get(0)))
        .unwrap();
    for row in rows {
        assert!(!row.contains("TEST_ONLY_PUBLIC_EXCERPT"));
        assert!(!row.contains("Make a draft"));
    }
}

#[test]
fn loopback_endpoint_observes_zero_denied_connections_and_exact_allowed_minimal_payload() {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    struct Endpoint {
        address: SocketAddr,
        known_usage: bool,
    }
    impl EgressTransport for Endpoint {
        fn provider_id(&self) -> &str {
            "test-codex"
        }
        fn send_checked(&self, r: &EgressRequest, live: &dyn Fn() -> bool) -> TransportOutcome {
            if !live() {
                return TransportOutcome::NotSent;
            }
            let mut stream = TcpStream::connect(self.address).unwrap();
            stream.write_all(&serde_json::to_vec(r).unwrap()).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            TransportOutcome::Sent {
                output: "independent fake endpoint fixture".into(),
                usage: self.known_usage.then_some(Usage {
                    input_tokens: 11,
                    output_tokens: 2,
                }),
            }
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let (db, policy, ledger) = open(tmp.path());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    ledger
        .configure("endpoint", BudgetUnit::Tokens, 100_000, epochs())
        .unwrap();
    let build = |enabled, known_usage| {
        EgressGateway::new(
            policy.clone(),
            ledger.clone(),
            Arc::new(|s, _, _| s.text == "TEST_ONLY_PUBLIC_EXCERPT 42"),
            EgressConfig {
                enabled,
                provider_id: "test-codex".into(),
                agent_resource: agent(),
                account_id: "endpoint".into(),
                price: price(),
                protocol_token_reserve: 1024,
                instruction_templates: std::collections::BTreeMap::from([(
                    "report".into(),
                    "Make a draft from the supplied public test excerpt.".into(),
                )]),
            },
            Arc::new(Endpoint {
                address: listener.local_addr().unwrap(),
                known_usage,
            }),
        )
        .unwrap()
    };
    assert!(build(false, true).prepare(request()).is_err());
    assert!(listener.accept().is_err());
    let g = build(true, true);
    assert!(g.prepare(request()).is_err());
    assert!(listener.accept().is_err());
    policy
        .replace_grants(1, grants(), "endpoint-grant")
        .unwrap();
    for known in [true, false] {
        let g = build(true, known);
        let r = request();
        let response = g
            .send(g.prepare(r.clone()).unwrap(), &AtomicBool::new(false))
            .unwrap();
        assert_eq!(response.usage_estimated, !known);
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(1)))
            .unwrap();
        let mut bytes = vec![];
        socket.read_to_end(&mut bytes).unwrap();
        let sent: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(sent["sources"].as_array().unwrap().len(), 1);
        assert_eq!(sent["sources"][0]["text"], r.sources[0].text);
        assert!(listener.accept().is_err());
    }
    let estimates:Vec<i64>=db.read_view().query(|c|c.query_map("SELECT estimated FROM mdl_budget_calls WHERE account_id='endpoint' ORDER BY estimated",[],|r|r.get(0))).unwrap();
    assert_eq!(estimates, vec![0, 1]);
}

fn open_with_policy(path: &std::path::Path) -> (Storage, Arc<PolicyService>, Arc<BudgetLedger>) {
    let mut registry = MigrationRegistry::default();
    registry
        .register(memoweave_model_gateway::budget::migration())
        .unwrap();
    registry
        .register(memoweave_model_gateway::budget::policy_migration())
        .unwrap();
    registry.register(memoweave_policy::migration()).unwrap();
    registry.register(journal_migration()).unwrap();
    let db = Storage::open(
        path.join("main.db"),
        DatabaseKey::from_bytes([41; 32]),
        &registry,
    )
    .unwrap();
    let key = ProfileKey::from_bytes(uuid::Uuid::from_u128(41), [41; 32]);
    let policy = Arc::new(
        PolicyService::open(
            db.module_writer("POL").unwrap(),
            db.read_view(),
            key.protected_document(path.join("policy.mwd"), "POL-intents")
                .unwrap(),
        )
        .unwrap(),
    );
    let ledger = Arc::new(BudgetLedger::new(
        db.module_writer("MDL").unwrap(),
        db.read_view(),
    ));
    (db, policy, ledger)
}

#[test]
fn per_harness_isolation_unlimited_tracking_reset_and_cold_reopen() {
    let tmp = tempfile::tempdir().unwrap();
    let hash = format!("{:x}", Sha256::digest(b"r40-budget-test"));
    let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-20T10:00:00Z")
        .unwrap()
        .to_utc();
    {
        let (_db, _policy, ledger) = open_with_policy(tmp.path());
        for acct in [
            "root-codex-question-v1",
            "root-harness-agy-v1",
            "root-harness-pi-v1",
            "root-harness-hermes-v1",
        ] {
            ledger
                .ensure_configured(acct, BudgetUnit::Tokens, 1_000_000, epochs())
                .unwrap();
        }
        // Spend 990_000 on Pi; other harnesses must stay completely isolated at 0.
        let job1 = JobId::new();
        let q1 = BudgetQuote {
            price: price(),
            input_tokens_estimate: 500_000,
            max_output_tokens: 490_000,
        };
        ledger
            .reserve_at("root-harness-pi-v1", job1, &hash, &q1, &json!({}), epochs(), t0)
            .unwrap();
        assert!(ledger.begin_send(job1, epochs()).unwrap());
        ledger
            .settle(
                job1,
                Some(Usage {
                    input_tokens: 800_000,
                    output_tokens: 190_000,
                }),
                false,
                epochs(),
            )
            .unwrap();
        assert_eq!(ledger.balance("root-harness-pi-v1").unwrap().spent, 990_000);
        for other in [
            "root-codex-question-v1",
            "root-harness-agy-v1",
            "root-harness-hermes-v1",
        ] {
            assert_eq!(ledger.balance(other).unwrap().spent, 0);
            assert_eq!(ledger.balance(other).unwrap().limit, 1_000_000);
        }
        // Capped Pi cannot reserve 20_000 more.
        let q_over = BudgetQuote {
            price: price(),
            input_tokens_estimate: 15_000,
            max_output_tokens: 5_000,
        };
        assert!(matches!(
            ledger.reserve_at(
                "root-harness-pi-v1",
                JobId::new(),
                &hash,
                &q_over,
                &json!({}),
                epochs(),
                t0
            ),
            Err(BudgetError::Exhausted)
        ));
        // Enable unlimited on Pi -> allows spending well beyond 1_000_000 while accurately tracking spent!
        let st = ledger
            .update_policy(
                "root-harness-pi-v1",
                BudgetUnit::Tokens,
                1_000_000,
                None,
                Some(true),
                None,
                epochs(),
                t0,
            )
            .unwrap();
        assert!(st.unlimited);
        assert_eq!(st.remaining, None);
        let job2 = JobId::new();
        let q_big = BudgetQuote {
            price: price(),
            input_tokens_estimate: 600_000,
            max_output_tokens: 200_000,
        };
        ledger
            .reserve_at("root-harness-pi-v1", job2, &hash, &q_big, &json!({}), epochs(), t0)
            .unwrap();
        assert!(ledger.begin_send(job2, epochs()).unwrap());
        ledger
            .settle(
                job2,
                Some(Usage {
                    input_tokens: 500_000,
                    output_tokens: 110_000,
                }),
                false,
                epochs(),
            )
            .unwrap();
        let st = ledger.status_at("root-harness-pi-v1", t0).unwrap();
        assert_eq!(st.spent, 1_600_000);
        assert_eq!(st.reserved, 0);
        assert!(st.unlimited);
        assert_eq!(st.remaining, None);
        // Re-cap Pi -> blocked again because spent (1.6M) > limit (1M).
        ledger
            .update_policy(
                "root-harness-pi-v1",
                BudgetUnit::Tokens,
                1_000_000,
                None,
                Some(false),
                None,
                epochs(),
                t0,
            )
            .unwrap();
        assert!(matches!(
            ledger.reserve_at(
                "root-harness-pi-v1",
                JobId::new(),
                &hash,
                &q_over,
                &json!({}),
                epochs(),
                t0
            ),
            Err(BudgetError::Exhausted)
        ));
        // Raising limit to 5_000_000 immediately unblocks Pi.
        let st = ledger
            .update_policy(
                "root-harness-pi-v1",
                BudgetUnit::Tokens,
                1_000_000,
                Some(5_000_000),
                None,
                None,
                epochs(),
                t0,
            )
            .unwrap();
        assert_eq!(st.limit, 5_000_000);
        assert_eq!(st.remaining, Some(3_400_000));
        // Resetting spent zeroes counter and persists last_reset_at.
        let st = ledger
            .reset_spent("root-harness-pi-v1", BudgetUnit::Tokens, 1_000_000, epochs(), t0)
            .unwrap();
        assert_eq!(st.spent, 0);
        assert_eq!(st.remaining, Some(5_000_000));
        assert!(st.last_reset_at.is_some());
        // Codex limit updated independently to unlimited + monthly.
        ledger
            .update_policy(
                "root-codex-question-v1",
                BudgetUnit::Tokens,
                1_000_000,
                Some(20_000_000),
                Some(true),
                Some(BudgetResetPeriod::Monthly),
                epochs(),
                t0,
            )
            .unwrap();
    }
    // Cold DB reopen verifies durable policy & reset state.
    let (_db, _policy, ledger) = open_with_policy(tmp.path());
    let pi = ledger.status_at("root-harness-pi-v1", t0).unwrap();
    assert_eq!(pi.limit, 5_000_000);
    assert_eq!(pi.spent, 0);
    assert!(!pi.unlimited);
    assert!(pi.last_reset_at.is_some());
    let codex = ledger.status_at("root-codex-question-v1", t0).unwrap();
    assert_eq!(codex.limit, 20_000_000);
    assert!(codex.unlimited);
    assert_eq!(codex.reset_period, BudgetResetPeriod::Monthly);
}

#[test]
fn daily_and_monthly_auto_reset_zero_spent_across_period_boundaries() {
    let tmp = tempfile::tempdir().unwrap();
    let hash = format!("{:x}", Sha256::digest(b"r40-period-test"));
    let day1 = chrono::DateTime::parse_from_rfc3339("2026-12-20T14:00:00Z")
        .unwrap()
        .to_utc();
    let day1_late = chrono::DateTime::parse_from_rfc3339("2026-12-20T23:59:59Z")
        .unwrap()
        .to_utc();
    let day2 = chrono::DateTime::parse_from_rfc3339("2026-12-21T00:01:00Z")
        .unwrap()
        .to_utc();
    let month1_end = chrono::DateTime::parse_from_rfc3339("2026-12-31T23:59:00Z")
        .unwrap()
        .to_utc();
    let month2_start = chrono::DateTime::parse_from_rfc3339("2027-01-01T00:01:00Z")
        .unwrap()
        .to_utc();
    let (_db, _policy, ledger) = open_with_policy(tmp.path());
    ledger
        .update_policy(
            "root-harness-hermes-v1",
            BudgetUnit::Tokens,
            1_000_000,
            Some(100_000),
            Some(false),
            Some(BudgetResetPeriod::Daily),
            epochs(),
            day1,
        )
        .unwrap();
    let q = BudgetQuote {
        price: price(),
        input_tokens_estimate: 60_000,
        max_output_tokens: 30_000,
    };
    let j1 = JobId::new();
    ledger
        .reserve_at("root-harness-hermes-v1", j1, &hash, &q, &json!({}), epochs(), day1)
        .unwrap();
    assert!(ledger.begin_send(j1, epochs()).unwrap());
    ledger
        .settle(
            j1,
            Some(Usage {
                input_tokens: 70_000,
                output_tokens: 20_000,
            }),
            false,
            epochs(),
        )
        .unwrap();
    // Same day: exhausted for another 90_000 reserve.
    assert!(matches!(
        ledger.reserve_at(
            "root-harness-hermes-v1",
            JobId::new(),
            &hash,
            &q,
            &json!({}),
            epochs(),
            day1_late
        ),
        Err(BudgetError::Exhausted)
    ));
    // Next day: status_at reports 0 spent & rolled over; reserve_at auto-resets and succeeds!
    let preview = ledger.status_at("root-harness-hermes-v1", day2).unwrap();
    assert_eq!(preview.spent, 0);
    assert!(preview.period_rolled_over);
    assert_eq!(preview.period_key.as_deref(), Some("2026-12-21"));
    let j2 = JobId::new();
    ledger
        .reserve_at("root-harness-hermes-v1", j2, &hash, &q, &json!({}), epochs(), day2)
        .unwrap();
    assert!(ledger.begin_send(j2, epochs()).unwrap());
    ledger
        .settle(
            j2,
            Some(Usage {
                input_tokens: 80_000,
                output_tokens: 15_000,
            }),
            false,
            epochs(),
        )
        .unwrap();
    let after_day2 = ledger.status_at("root-harness-hermes-v1", day2).unwrap();
    assert_eq!(after_day2.spent, 95_000);
    assert!(!after_day2.period_rolled_over);

    // Switch to Monthly on Dec 21: Dec 31 is still exhausted, Jan 1 auto-resets!
    ledger
        .update_policy(
            "root-harness-hermes-v1",
            BudgetUnit::Tokens,
            1_000_000,
            None,
            None,
            Some(BudgetResetPeriod::Monthly),
            epochs(),
            day2,
        )
        .unwrap();
    assert!(matches!(
        ledger.reserve_at(
            "root-harness-hermes-v1",
            JobId::new(),
            &hash,
            &q,
            &json!({}),
            epochs(),
            month1_end
        ),
        Err(BudgetError::Exhausted)
    ));
    let preview_m2 = ledger.status_at("root-harness-hermes-v1", month2_start).unwrap();
    assert_eq!(preview_m2.spent, 0);
    assert!(preview_m2.period_rolled_over);
    assert_eq!(preview_m2.period_key.as_deref(), Some("2027-01"));
    let j3 = JobId::new();
    ledger
        .reserve_at(
            "root-harness-hermes-v1",
            j3,
            &hash,
            &q,
            &json!({}),
            epochs(),
            month2_start,
        )
        .unwrap();
    assert!(ledger.begin_send(j3, epochs()).unwrap());
    ledger
        .settle(
            j3,
            Some(Usage {
                input_tokens: 10_000,
                output_tokens: 2_000,
            }),
            false,
            epochs(),
        )
        .unwrap();
    let after_m2 = ledger.status_at("root-harness-hermes-v1", month2_start).unwrap();
    assert_eq!(after_m2.spent, 12_000);
    assert_eq!(after_m2.period_key.as_deref(), Some("2027-01"));
}
