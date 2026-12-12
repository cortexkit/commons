use std::collections::BTreeSet;

use cortexkit_fleet_records::{
    effective, select_setting, Cancel, GrantFacts, Record, RemovalFacts, RowFacts, Setting,
    SettingSubject, Signer,
};
use sha2::{Digest, Sha256};

struct Cases(u64);

impl Cases {
    fn next(&mut self, bound: u64) -> u64 {
        // A fixed seed makes failures reproducible on every platform.
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 32) % bound
    }

    fn shuffle<T>(&mut self, values: &mut [T]) {
        for i in (1..values.len()).rev() {
            let j = self.next(i as u64 + 1) as usize;
            values.swap(i, j);
        }
    }
}

fn id(n: u64) -> String {
    format!("{n:032x}")
}

fn rows() -> Vec<RowFacts> {
    (0..3)
        .map(|row| RowFacts {
            row_key: format!("holder|test:{row}|*"),
            subject: format!("test:{row}"),
            actions: BTreeSet::from(["read".into(), "write".into()]),
        })
        .collect()
}

#[test]
fn fleet_property_input_permutations_preserve_effective_set() {
    let mut cases = Cases(0x9861a5);
    for seed in 0..250 {
        let mut grants: Vec<_> = (0..6)
            .map(|i| GrantFacts {
                grant_id: id(i),
                issued_at_ms: cases.next(10),
                expires_at_ms: (cases.next(2) == 1).then(|| cases.next(10)),
                replaces: if i > 0 && cases.next(4) == 0 {
                    vec![id(cases.next(i))]
                } else {
                    vec![]
                },
                rows: rows(),
            })
            .collect();
        let mut removals: Vec<_> = (0..7)
            .map(|i| {
                let row = cases.next(3);
                let row_key = (cases.next(2) == 1).then(|| format!("holder|test:{row}|*"));
                let action_id = (cases.next(2) == 1).then(|| "write".into());
                let cancel = if cases.next(2) == 0 {
                    Cancel::Subject {
                        subject: format!("test:{row}"),
                        row_key,
                        action_id,
                    }
                } else {
                    Cancel::Grant {
                        grant_id: id(cases.next(6)),
                        row_key,
                        action_id,
                    }
                };
                RemovalFacts {
                    id: id(i),
                    issued_at_ms: cases.next(10),
                    cancels: vec![cancel],
                }
            })
            .collect();
        let now = cases.next(12);
        let expected = effective(&grants, &removals, now);
        for _ in 0..12 {
            cases.shuffle(&mut grants);
            cases.shuffle(&mut removals);
            for grant in &mut grants {
                cases.shuffle(&mut grant.rows);
            }
            assert_eq!(effective(&grants, &removals, now), expected, "case {seed}");
        }
    }
}

#[test]
fn fleet_property_cancel_cannot_be_outranked() {
    let mut cases = Cases(0x1af035);
    for seed in 0..250 {
        let high = 10 + cases.next(1_000_000);
        let high_id = id(high);
        let grant = GrantFacts {
            grant_id: high_id.clone(),
            issued_at_ms: high,
            expires_at_ms: None,
            replaces: vec![id(9)],
            rows: rows(),
        };
        let original = GrantFacts {
            grant_id: id(9),
            issued_at_ms: 9,
            replaces: vec![],
            ..grant.clone()
        };
        let target = &grant.rows[cases.next(3) as usize].row_key;
        let cancel = if cases.next(2) == 0 {
            Cancel::Subject {
                subject: target.split('|').nth(1).unwrap().into(),
                row_key: Some(target.clone()),
                action_id: Some("read".into()),
            }
        } else {
            Cancel::Grant {
                grant_id: high_id.clone(),
                row_key: Some(target.clone()),
                action_id: Some("read".into()),
            }
        };
        let at = if matches!(cancel, Cancel::Subject { .. }) {
            high + 1
        } else {
            1
        };
        let removal = RemovalFacts {
            id: id(1),
            issued_at_ms: at,
            cancels: vec![cancel],
        };
        let mut grants = vec![grant.clone(), original, grant.clone()];
        let before = effective(&grants, &[], high + 2);
        assert_eq!(before.0[target]["read"], BTreeSet::from([high_id.clone()]));
        for _ in 0..4 {
            cases.shuffle(&mut grants);
            let after = effective(&grants, std::slice::from_ref(&removal), high + 2);
            assert!(!after.0[target].contains_key("read"), "case {seed}");
            assert_eq!(after.0[target]["write"], BTreeSet::from([high_id.clone()]));
        }
    }
}

#[test]
fn fleet_property_subject_cutoff_is_strict_and_scoped() {
    let mut cases = Cases(0xc112);
    for _ in 0..250 {
        let at = 1 + cases.next(1_000_000);
        let grants = [at - 1, at, at + 1].map(|time| GrantFacts {
            grant_id: id(time),
            issued_at_ms: time,
            expires_at_ms: None,
            replaces: vec![],
            rows: rows(),
        });
        let removals = [RemovalFacts {
            id: id(0),
            issued_at_ms: at,
            cancels: vec![Cancel::Subject {
                subject: "test:1".into(),
                row_key: None,
                action_id: None,
            }],
        }];
        let out = effective(&grants, &removals, at + 2);
        assert_eq!(
            out.0["holder|test:1|*"]["read"],
            BTreeSet::from([id(at), id(at + 1)])
        );
        assert_eq!(
            out.0["holder|test:0|*"]["read"],
            BTreeSet::from([id(at - 1), id(at), id(at + 1)])
        );
    }
}

#[test]
fn fleet_property_replacement_inherits_only_preexisting_grant_cancel() {
    let mut cases = Cases(0x55abe);
    for seed in 0..250 {
        let length = 1 + cases.next(7);
        let removal_at = 100 + cases.next(1000);
        let row_key = "holder|test:1|*";
        let removal = RemovalFacts {
            id: id(99),
            issued_at_ms: removal_at,
            cancels: vec![Cancel::Grant {
                grant_id: id(0),
                row_key: Some(row_key.into()),
                action_id: Some("read".into()),
            }],
        };
        for (replacement_at, may_read) in [
            (removal_at - 1, false),
            (removal_at, true),
            (removal_at + 1, true),
        ] {
            let mut grants: Vec<_> = (0..=length)
                .map(|i| GrantFacts {
                    grant_id: id(i),
                    issued_at_ms: if i == length { replacement_at } else { i },
                    expires_at_ms: (i == 1 && i != length).then_some(20),
                    replaces: if i == 0 { vec![] } else { vec![id(i - 1)] },
                    rows: rows(),
                })
                .collect();
            let winner = id(length);
            for _ in 0..4 {
                cases.shuffle(&mut grants);
                let result = effective(&grants, std::slice::from_ref(&removal), removal_at + 2);
                assert_eq!(
                    result.0[row_key].get("read"),
                    may_read.then(|| BTreeSet::from([winner.clone()])).as_ref(),
                    "case {seed}, chain length {length}"
                );
                assert_eq!(result.0[row_key]["write"], BTreeSet::from([winner.clone()]));
                assert_eq!(
                    result.0["holder|test:0|*"]["read"],
                    BTreeSet::from([winner.clone()])
                );
            }
        }
    }
}

#[test]
fn fleet_property_settings_resolve_same_id_conflicts_in_every_arrival_order() {
    let mut cases = Cases(0x6eda7);
    let subject = SettingSubject {
        guard: "fixture-guard".into(),
        key: "/limit".into(),
    };
    let base = Setting {
        id: id(7),
        fleet_id: "fixture-fleet".into(),
        issuer: "fixture-guard".into(),
        subject: subject.clone(),
        value_digest: format!("{:064x}", 0),
        supersedes: Some(id(3)),
        generation: 3,
        issued_at_ms: 10,
        signer: Signer::Device {
            fingerprint: format!("{:064x}", 7),
        },
    };
    let digest = |setting: &Setting| {
        // Use the canonical wire document, not the value digest or the order of the fields.
        Sha256::digest(serde_jcs::to_vec(&Record::Setting(setting.clone())).unwrap())
    };
    for iteration in 0..250 {
        let changed = Setting {
            value_digest: format!("{:064x}", iteration + 1),
            ..base.clone()
        };
        let (loser, winner) = if digest(&base) > digest(&changed) {
            (&changed, &base)
        } else {
            (&base, &changed)
        };
        let low_id = Setting {
            id: id(6),
            ..base.clone()
        };
        let old = Setting {
            id: id(9),
            generation: 1,
            supersedes: None,
            ..base.clone()
        };
        let unrelated = Setting {
            subject: SettingSubject {
                key: "/other".into(),
                ..subject.clone()
            },
            generation: 99,
            ..base.clone()
        };
        let mut settings = [
            base.clone(),
            base.clone(),
            changed.clone(),
            old,
            low_id.clone(),
            unrelated,
        ];
        for _ in 0..8 {
            cases.shuffle(&mut settings);
            let picked = select_setting(&settings, &subject).unwrap();
            assert_eq!(picked.current, winner, "iteration {iteration}");
            assert_eq!(picked.conflicts.len(), 1);
            assert_eq!(picked.conflicts[&3], [&low_id, loser, winner]);
        }
    }
}
