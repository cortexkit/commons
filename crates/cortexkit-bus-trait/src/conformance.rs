use async_trait::async_trait;

use crate::{BusError, Register, RegisterEntry, RegisterUpdate, RegisterWatch, WatchEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    InMemory,
    Nats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropertySet {
    Parity,
    NatsOnly,
}

impl PropertySet {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Parity => "parity",
            Self::NatsOnly => "nats-only",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PropertySpec {
    pub name: &'static str,
    pub set: PropertySet,
}

pub const CONFORMANCE_PROPERTIES: &[PropertySpec] = &[
    PropertySpec {
        name: "publish_ack_monotonic_sequence",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "consumer_replay_within_process_lifetime",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "stream_delivery_count_rises_on_each_nak",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "stream_term_is_never_redelivered",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "stream_in_progress_extends_ack_wait",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "register_revision",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "register_absent_vs_empty",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "watch_snapshot_then_updates_with_connection_flag",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "work_redelivery_count",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "work_cap_exhaustion_and_dead_letter",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "full_work_queue_names_exhausted_limit",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "error_taxonomy_and_boundary_mapping",
        set: PropertySet::Parity,
    },
    PropertySpec {
        name: "cursor_survives_process_restart",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "cursor_survives_credential_rotation",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "cursor_survives_device_rekey",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "server_enforced_grant_denial",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "reconnect_refusal_after_revocation",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "asynchronous_permission_violation_and_sentinel_attribution",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "leaf_behaviour",
        set: PropertySet::NatsOnly,
    },
    PropertySpec {
        name: "system_events",
        set: PropertySet::NatsOnly,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyApplicability {
    Applicable,
    NotApplicable { reason: &'static str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyClassification {
    pub property: PropertySpec,
    pub applicability: PropertyApplicability,
}

pub fn classify_properties(backend: BackendKind) -> Vec<PropertyClassification> {
    CONFORMANCE_PROPERTIES
        .iter()
        .copied()
        .map(|property| {
            let applicability = match (backend, property.set) {
                (BackendKind::InMemory, PropertySet::NatsOnly) => {
                    PropertyApplicability::NotApplicable {
                        reason:
                            "in-memory has no persisted process state, leaf, or server enforcement",
                    }
                }
                _ => PropertyApplicability::Applicable,
            };
            PropertyClassification {
                property,
                applicability,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyOutcome {
    Passed,
    Failed { reason: String },
    NotApplicable { reason: String },
}

#[async_trait]
pub trait ConformanceBackend: Send + Sync {
    fn backend_kind(&self) -> BackendKind;
    async fn probe(&self, property: PropertySpec) -> PropertyOutcome;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConformanceReport {
    pub backend: BackendKind,
    pub property_set: PropertySet,
    pub property_set_name: &'static str,
    pub outcomes: Vec<(PropertySpec, PropertyOutcome)>,
}

impl ConformanceReport {
    pub fn passed(&self) -> bool {
        self.outcomes
            .iter()
            .all(|(_, outcome)| matches!(outcome, PropertyOutcome::Passed))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SuiteBug {
    NatsOnlyAssertedAgainstInMemory,
    ApplicablePropertyReportedNotApplicable { property: &'static str },
}

pub async fn run_conformance<B: ConformanceBackend>(
    backend: &B,
    property_set: PropertySet,
) -> Result<ConformanceReport, SuiteBug> {
    if backend.backend_kind() == BackendKind::InMemory && property_set == PropertySet::NatsOnly {
        return Err(SuiteBug::NatsOnlyAssertedAgainstInMemory);
    }

    let mut outcomes = Vec::new();
    for property in CONFORMANCE_PROPERTIES
        .iter()
        .copied()
        .filter(|property| property.set == property_set)
    {
        let outcome = backend.probe(property).await;
        if matches!(outcome, PropertyOutcome::NotApplicable { .. }) {
            return Err(SuiteBug::ApplicablePropertyReportedNotApplicable {
                property: property.name,
            });
        }
        outcomes.push((property, outcome));
    }

    Ok(ConformanceReport {
        backend: backend.backend_kind(),
        property_set,
        property_set_name: property_set.name(),
        outcomes,
    })
}

/// Checks which keys [`Register::watch`] selects for an empty prefix, a trailing
/// dot and a bare name, in its snapshot and in its updates. A backend runs this
/// when it is probed for how its watches deliver a snapshot and then updates,
/// the property `watch_snapshot_then_updates_with_connection_flag`.
///
/// It also checks that a watch doesn't report the delete of a key that was gone
/// before its snapshot.
///
/// `register` must be empty and have no other writer. The check waits for every
/// update that it expects, so a backend whose watches can block needs a timeout
/// around it.
pub async fn check_register_watch_prefixes<R: Register>(register: &R) -> Result<(), String> {
    const KEYS: [&str; 3] = ["module", "module.a", "modules.a"];
    const WATCHES: [(&str, &[&str]); 4] = [
        ("", &KEYS),
        ("module", &["module"]),
        ("module.", &["module.a"]),
        ("mod", &[]),
    ];

    for key in KEYS.into_iter().chain(["mod"]) {
        register
            .put(key, b"first".to_vec())
            .await
            .map_err(describe)?;
    }
    register.delete("mod").await.map_err(describe)?;
    let mut watches = Vec::new();
    for (prefix, expected) in WATCHES {
        let mut watch = register.watch(prefix).await.map_err(describe)?;
        let entries = match watch.next().await.map_err(describe)? {
            WatchEvent::Snapshot { entries, .. } => entries,
            WatchEvent::Update(update) => {
                return Err(format!(
                    "watch({prefix:?}) started with {update:?} instead of a snapshot"
                ));
            }
        };
        let mut keys = entries
            .iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>();
        keys.sort_unstable();
        if keys != expected {
            return Err(format!(
                "the snapshot of watch({prefix:?}) had the keys {keys:?}, expected {expected:?}"
            ));
        }
        watches.push((prefix, expected, watch));
    }

    // Each update is read before the next write, because a register that keeps
    // one revision of a key may skip an overwritten one. An update to a key
    // outside the prefix shows up when the next expected one is read, so every
    // round but the last is followed by another.
    for delete in [false, true, false] {
        for key in KEYS {
            let written = if delete {
                RegisterUpdate::Delete(register.delete(key).await.map_err(describe)?)
            } else {
                let value = b"second".to_vec();
                RegisterUpdate::Put(RegisterEntry {
                    key: key.into(),
                    value: value.clone(),
                    revision: register.put(key, value).await.map_err(describe)?,
                })
            };
            let written = WatchEvent::Update(written);
            for (prefix, expected, watch) in &mut watches {
                if !expected.contains(&key) {
                    continue;
                }
                expect_event(prefix, watch, &written).await?;
            }
        }
    }

    // `watch("mod")` hasn't been read since its snapshot, because no write was
    // to its key. Whatever else reached it comes before the update to that key.
    let written = WatchEvent::Update(RegisterUpdate::Put(RegisterEntry {
        key: "mod".into(),
        value: b"last".to_vec(),
        revision: register
            .put("mod", b"last".to_vec())
            .await
            .map_err(describe)?,
    }));
    for (prefix, _, watch) in &mut watches {
        if matches!(*prefix, "" | "mod") {
            expect_event(prefix, watch, &written).await?;
        }
    }
    Ok(())
}

async fn expect_event(
    prefix: &str,
    watch: &mut impl RegisterWatch,
    expected: &WatchEvent,
) -> Result<(), String> {
    let event = watch.next().await.map_err(describe)?;
    if event != *expected {
        return Err(format!(
            "watch({prefix:?}) delivered {event:?}, expected {expected:?}"
        ));
    }
    Ok(())
}

fn describe(error: BusError) -> String {
    format!("{error:?}")
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{BusResult, RegisterValue, Revision, Tombstone};

    type Selects = fn(&str, &str) -> bool;

    fn documented_rule(prefix: &str, key: &str) -> bool {
        match prefix {
            "" => true,
            "module." => key == "module.a",
            _ => key == prefix,
        }
    }

    fn byte_prefix(prefix: &str, key: &str) -> bool {
        key.starts_with(prefix)
    }

    /// Only the watch whose key nobody has written yet gets too much.
    fn leaks_into_mod(prefix: &str, key: &str) -> bool {
        prefix == "mod" || documented_rule(prefix, key)
    }

    /// A register whose snapshot and updates each select keys by their own rule.
    #[derive(Clone)]
    struct LogRegister {
        log: Arc<Mutex<Vec<RegisterUpdate>>>,
        snapshot_selects: Selects,
        update_selects: Selects,
        /// Whether a watch reports the deletes from before its snapshot.
        repeats_deletes: bool,
    }

    impl LogRegister {
        fn new(snapshot_selects: Selects, update_selects: Selects) -> Self {
            Self {
                log: Arc::default(),
                snapshot_selects,
                update_selects,
                repeats_deletes: false,
            }
        }
    }

    struct LogWatch {
        register: LogRegister,
        prefix: String,
        position: usize,
        snapshot_position: usize,
        snapshot: Option<WatchEvent>,
    }

    #[async_trait]
    impl RegisterWatch for LogWatch {
        async fn next(&mut self) -> BusResult<WatchEvent> {
            if let Some(snapshot) = self.snapshot.take() {
                return Ok(snapshot);
            }
            let log = self.register.log.lock().unwrap();
            while let Some(update) = log.get(self.position) {
                let is_old = self.position < self.snapshot_position;
                self.position += 1;
                let key = match update {
                    RegisterUpdate::Put(_) if is_old => continue,
                    RegisterUpdate::Put(entry) => &entry.key,
                    RegisterUpdate::Delete(tombstone) => &tombstone.key,
                };
                if (self.register.update_selects)(&self.prefix, key) {
                    return Ok(WatchEvent::Update(update.clone()));
                }
            }
            Err(BusError::unavailable("no update"))
        }

        fn has_snapshot(&self) -> bool {
            self.snapshot.is_none()
        }
    }

    #[async_trait]
    impl Register for LogRegister {
        type Watch = LogWatch;

        async fn put(&self, key: &str, value: Vec<u8>) -> BusResult<Revision> {
            let mut log = self.log.lock().unwrap();
            let revision = Revision(log.len() as u64 + 1);
            log.push(RegisterUpdate::Put(RegisterEntry {
                key: key.into(),
                value,
                revision,
            }));
            Ok(revision)
        }

        async fn get(&self, key: &str) -> BusResult<RegisterValue> {
            Err(BusError::absent(key))
        }

        async fn delete(&self, key: &str) -> BusResult<Tombstone> {
            let mut log = self.log.lock().unwrap();
            let tombstone = Tombstone {
                key: key.into(),
                revision: Revision(log.len() as u64 + 1),
            };
            log.push(RegisterUpdate::Delete(tombstone.clone()));
            Ok(tombstone)
        }

        async fn watch(&self, prefix: &str) -> BusResult<LogWatch> {
            let log = self.log.lock().unwrap();
            let mut entries = Vec::<RegisterEntry>::new();
            for update in log.iter() {
                match update {
                    RegisterUpdate::Put(entry) => entries.push(entry.clone()),
                    RegisterUpdate::Delete(gone) => entries.retain(|entry| entry.key != gone.key),
                }
            }
            entries.retain(|entry| (self.snapshot_selects)(prefix, &entry.key));
            let position = log.len();
            Ok(LogWatch {
                register: self.clone(),
                prefix: prefix.into(),
                position: if self.repeats_deletes { 0 } else { position },
                snapshot_position: position,
                snapshot: Some(WatchEvent::Snapshot {
                    entries,
                    revision: Revision(position as u64),
                }),
            })
        }
    }

    struct WatchPrefixes(LogRegister);

    #[async_trait]
    impl ConformanceBackend for WatchPrefixes {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Nats
        }

        async fn probe(&self, property: PropertySpec) -> PropertyOutcome {
            if property.name != "watch_snapshot_then_updates_with_connection_flag" {
                return PropertyOutcome::Passed;
            }
            match check_register_watch_prefixes(&self.0).await {
                Ok(()) => PropertyOutcome::Passed,
                Err(reason) => PropertyOutcome::Failed { reason },
            }
        }
    }

    #[tokio::test]
    async fn watches_that_select_other_keys_fail_the_watch_property() {
        let cases: [(Selects, Selects, &[&str]); 4] = [
            (documented_rule, documented_rule, &[]),
            (
                byte_prefix,
                documented_rule,
                &["watch_snapshot_then_updates_with_connection_flag"],
            ),
            (
                documented_rule,
                byte_prefix,
                &["watch_snapshot_then_updates_with_connection_flag"],
            ),
            (
                documented_rule,
                leaks_into_mod,
                &["watch_snapshot_then_updates_with_connection_flag"],
            ),
        ];
        for (snapshot_selects, update_selects, expected) in cases {
            let backend = WatchPrefixes(LogRegister::new(snapshot_selects, update_selects));
            let report = run_conformance(&backend, PropertySet::Parity)
                .await
                .expect("parity run should be valid");
            let failed = report
                .outcomes
                .iter()
                .filter(|(_, outcome)| *outcome != PropertyOutcome::Passed)
                .map(|(property, _)| property.name)
                .collect::<Vec<_>>();
            assert_eq!(failed, expected, "{:?}", report.outcomes);
        }
    }

    #[tokio::test]
    async fn a_watch_that_repeats_an_older_delete_fails_the_check() {
        let mut register = LogRegister::new(documented_rule, documented_rule);
        assert_eq!(check_register_watch_prefixes(&register).await, Ok(()));
        register.log = Arc::default();
        register.repeats_deletes = true;
        let error = check_register_watch_prefixes(&register).await.unwrap_err();
        assert!(error.contains("delivered Update(Delete"), "{error}");
    }

    struct WeakenedNats;

    #[async_trait]
    impl ConformanceBackend for WeakenedNats {
        fn backend_kind(&self) -> BackendKind {
            BackendKind::Nats
        }

        async fn probe(&self, property: PropertySpec) -> PropertyOutcome {
            match property.set {
                PropertySet::Parity => PropertyOutcome::Passed,
                PropertySet::NatsOnly => PropertyOutcome::Failed {
                    reason: "fixture intentionally has only parity semantics".into(),
                },
            }
        }
    }

    #[tokio::test]
    async fn weakened_nats_fixture_passes_parity_but_fails_nats_only() {
        let parity = run_conformance(&WeakenedNats, PropertySet::Parity)
            .await
            .expect("parity run should be valid");
        let nats_only = run_conformance(&WeakenedNats, PropertySet::NatsOnly)
            .await
            .expect("NATS-only run should be valid for a NATS fixture");

        assert_eq!(parity.property_set_name, "parity");
        assert!(parity.passed());
        assert_eq!(nats_only.property_set_name, "nats-only");
        assert!(!nats_only.passed());
    }

    #[test]
    fn in_memory_classifies_every_nats_only_property_as_not_applicable() {
        let classifications = classify_properties(BackendKind::InMemory);
        for row in classifications
            .iter()
            .filter(|row| row.property.set == PropertySet::NatsOnly)
        {
            assert!(matches!(
                row.applicability,
                PropertyApplicability::NotApplicable { .. }
            ));
        }
    }
}
