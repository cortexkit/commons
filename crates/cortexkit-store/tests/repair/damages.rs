//! One kind of damage after the other, and then a few hundred at random.

use std::{collections::BTreeMap, sync::Mutex};

use cortexkit_store::repair::{
    kit::{make_unreadable, Contents, Damager, PageFacts, PageUse, Random},
    refusal, RepairEnd, Repaired,
};

use crate::sample::{fresh, fresh_other, healthy, other_format, repair_and_compare, Folder};

fn damaged(seed: u64, damage: impl FnOnce(&mut Damager)) -> (Folder, RepairEnd) {
    let folder = fresh();
    damage(&mut Damager::new(&folder.store(), seed).unwrap());
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert!(wrong.is_empty(), "{wrong:#?}\n{end:?}");
    (folder, end)
}

fn repaired(end: RepairEnd) -> Repaired {
    match end {
        RepairEnd::Repaired(report) => report,
        other => panic!("{other:?}"),
    }
}

fn refused(end: RepairEnd) -> (String, Option<String>) {
    match end {
        RepairEnd::NotRepairable(refusal) => (refusal.code.into_owned(), refusal.table),
        other => panic!("{other:?}"),
    }
}

fn missing_tables(report: &Repaired) -> Vec<&str> {
    report
        .missing
        .iter()
        .map(|one| one.table.as_str())
        .collect()
}

#[test]
fn a_healthy_database_is_left_alone() {
    let (_folder, end) = damaged(1, |_| {});
    assert_eq!(end, RepairEnd::NotDamaged);
}

#[test]
fn a_lost_leaf_of_a_judged_table_costs_the_things_on_it() {
    for noise in [false, true] {
        let (_folder, end) = damaged(2, |damager| {
            let page = damager.any_page_of("messages", PageUse::Leaf).unwrap();
            if noise {
                damager.noise(page).unwrap();
            } else {
                damager.zeros(page).unwrap();
            }
        });
        let report = repaired(end);
        assert_eq!(missing_tables(&report), ["messages"]);
        let missing = &report.missing[0];
        assert!(missing.exact && !missing.rows.is_empty(), "{missing:?}");
        assert!(missing.rows.iter().all(|row| row.column("chat").is_some()));
        let settled = report.settled.unwrap();
        assert!((1..=20).contains(&settled.removed.len()), "{settled:?}");
    }
}

/// The leaves below it are whole, and an index knows every row on them.
#[test]
fn a_lost_inner_page_costs_nothing_where_an_index_knows_the_rows() {
    for usage in [PageUse::Inner, PageUse::Leaf] {
        let (_folder, end) = damaged(3, |damager| {
            let page = damager.any_page_of("tasks", usage).unwrap();
            damager.zeros(page).unwrap();
        });
        let report = repaired(end);
        let missing: usize = report.missing.iter().map(|one| one.rows.len()).sum();
        assert_eq!(missing == 0, usage == PageUse::Inner, "{missing}");
        assert!(missing < 300, "{missing}");
    }
}

#[test]
fn a_lost_page_of_a_table_without_row_numbers_is_named_by_its_index() {
    for usage in [PageUse::Leaf, PageUse::Inner] {
        let (_folder, end) = damaged(4, |damager| {
            let page = damager.any_page_of("labels", usage).unwrap();
            damager.zeros(page).unwrap();
        });
        let report = repaired(end);
        assert_eq!(missing_tables(&report), ["labels"]);
        // What comes back from below an inner page has weights that no index holds.
        let missing = &report.missing[0];
        assert_eq!(missing.exact, usage == PageUse::Leaf);
        assert_eq!(missing.unconfirmed.is_some(), usage == PageUse::Inner);
        assert!(report.missing[0].rows[0].column("name").is_some());
    }
}

#[test]
fn a_table_that_can_be_made_again_is_emptied() {
    for table in ["pages", "days"] {
        let (_folder, end) = damaged(5, |damager| {
            let page = damager.any_page_of(table, PageUse::Leaf).unwrap();
            damager.noise(page).unwrap();
        });
        let report = repaired(end);
        assert_eq!(report.emptied, [table]);
        assert_eq!(report.settled, None);
    }
}

#[test]
fn a_damaged_index_is_made_again_and_nothing_is_missing() {
    for index in [
        "messages_by_chat",
        "tasks_by_chat",
        "open_tasks",
        "tasks_by_state",
        "labels_by_name",
        "sqlite_autoindex_jobs_1",
        "sqlite_autoindex_pages_1",
        "days_by_day",
    ] {
        for inner in [false, true] {
            let (_folder, end) = damaged(6, |damager| {
                let usage = if inner { PageUse::Inner } else { PageUse::Leaf };
                let Some(page) = damager.any_page_of(index, usage) else {
                    // The index has only one page.
                    let page = damager.any_page_of(index, PageUse::Leaf).unwrap();
                    return damager.zeros(page).unwrap();
                };
                damager.noise(page).unwrap();
            });
            let report = repaired(end);
            assert_eq!(report.missing, [], "{index}");
            assert_eq!(report.settled, None);
        }
    }
}

#[test]
fn a_damaged_search_index_is_made_again_from_its_content() {
    for (part, name) in [("found_data", "found"), ("notes_data", "notes")] {
        let (_folder, end) = damaged(7, |damager| {
            let page = damager.any_page_of(part, PageUse::Leaf).unwrap();
            damager.zeros(page).unwrap();
        });
        let report = repaired(end);
        assert_eq!(report.missing, []);
        assert_eq!(report.reindexed, [name]);
    }
}

#[test]
fn a_lost_row_of_a_search_tables_own_content_is_named() {
    let (_folder, end) = damaged(8, |damager| {
        let page = damager.any_page_of("notes_content", PageUse::Leaf).unwrap();
        damager.zeros(page).unwrap();
    });
    let report = repaired(end);
    assert_eq!(missing_tables(&report), ["notes"]);
    assert_eq!(report.reindexed, ["notes"]);
}

#[test]
fn one_missing_promise_ends_the_repair() {
    for table in ["jobs", "sent", "identity"] {
        let (_folder, end) = damaged(9, |damager| {
            let page = damager.any_page_of(table, PageUse::Leaf).unwrap();
            damager.zeros(page).unwrap();
        });
        assert_eq!(
            refused(end),
            (refusal::PROMISE_MISSING.to_owned(), Some(table.to_owned()))
        );
    }
}

#[test]
fn the_crates_own_tables_are_promises() {
    for table in [
        "cortexkit_owner",
        "cortexkit_schema_version",
        "cortexkit_fence",
    ] {
        let (_folder, end) = damaged(10, |damager| {
            let page = damager.any_page_of(table, PageUse::Leaf).unwrap();
            damager.noise(page).unwrap();
        });
        assert_eq!(
            refused(end),
            (refusal::PROMISE_MISSING.to_owned(), Some(table.to_owned()))
        );
    }
}

#[test]
fn a_damaged_table_of_tables_ends_the_repair() {
    let (_folder, end) = damaged(11, |damager| damager.noise(1).unwrap());
    assert_eq!(refused(end).0, refusal::SCHEMA_UNREADABLE);
    let (_folder, end) = damaged(11, |damager| {
        let page = damager.any_page_of("sqlite_schema", PageUse::Leaf).unwrap();
        damager.zeros(page).unwrap();
    });
    assert_eq!(refused(end).0, refusal::SCHEMA_UNREADABLE);
}

#[test]
fn a_pointer_that_leads_elsewhere_costs_few_rows() {
    for seed in 0..16 {
        let (_folder, end) = damaged(seed, |damager| {
            let page = damager.any_page_of("tasks", PageUse::Leaf).unwrap();
            damager.wrong_cell_pointer(page).unwrap();
        });
        let report = repaired(end);
        assert_eq!(missing_tables(&report), ["tasks"]);
        // The entry it leads to can lie across a neighbour. Then nothing tells
        // which of the two is whole.
        let lost = report.missing[0].rows.len();
        assert!((1..=2).contains(&lost), "seed {seed}: {lost}");
    }
}

#[test]
fn a_wrong_page_number_in_an_inner_page_is_found() {
    for (nth, instead) in ["sent", "messages", "jobs", "tasks_by_chat"]
        .iter()
        .enumerate()
    {
        let (_folder, end) = damaged(20 + nth as u64, |damager| {
            let page = damager.any_page_of("tasks", PageUse::Inner).unwrap();
            let instead = damager.any_page_of(instead, PageUse::Leaf).unwrap();
            damager.wrong_child(page, instead).unwrap();
        });
        match end {
            // The page that isn't led to any more is put back.
            RepairEnd::Repaired(report) => {
                assert!(
                    report.missing.iter().all(|one| one.table == "tasks"),
                    "{report:?}"
                );
            }
            // Both trees claim the page, and its rows would fit into either.
            RepairEnd::NotRepairable(refusal) => {
                assert_eq!(refusal.code, refusal::PROMISE_MISSING, "{refusal}");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_child_replaced_by_a_page_further_down_is_found() {
    // The page is in the right range and nobody else can be asked about it.
    let folder = fresh();
    let mut damager = Damager::new(&folder.store(), 3).unwrap();
    let leaves = damager.pages_of("sent", PageUse::Leaf);
    let inner = damager.any_page_of("sent", PageUse::Inner).unwrap();
    damager
        .wrong_child(inner, leaves[leaves.len() / 2])
        .unwrap();
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert_eq!(wrong, [""; 0]);
    assert_eq!(refused(end).0, refusal::PROMISE_MISSING);
}

#[test]
fn a_file_cut_in_the_middle_is_read_as_far_as_it_goes() {
    let folder = fresh();
    let damager = Damager::new(&folder.store(), 1).unwrap();
    // The last page that holds anything of a promise or of the table of tables.
    let needed = damager
        .pages
        .iter()
        .filter(|page| {
            ["jobs", "sent", "identity"].contains(&page.owner.as_str())
                || page.owner.starts_with("cortexkit_")
        })
        .map(|page| page.page)
        .max()
        .unwrap();
    let count = damager.pages.len() as u32;
    damager.cut(count / 2).unwrap();
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert_eq!(wrong, [""; 0]);
    assert!(needed > count / 2, "the test needs another place to cut");
    assert_eq!(refused(end).0, refusal::PROMISE_MISSING);

    // Every promise is still there. Whether the program can judge what is
    // missing of the rest, depends on the indexes that are left.
    let (_folder, end) = damaged(1, |damager| damager.cut(needed).unwrap());
    match end {
        RepairEnd::Repaired(report) => assert!(!report.missing.is_empty(), "{report:?}"),
        other => assert_eq!(refused(other).0, "unknown_chats"),
    }
}

#[test]
fn a_lost_part_of_a_long_value_costs_its_row() {
    for seed in 0..12 {
        let (_folder, end) = damaged(seed, |damager| {
            let page = damager.any_page_of("messages", PageUse::Overflow).unwrap();
            if damager.is_last_part(page).unwrap() {
                damager.noise(page).unwrap();
            } else {
                damager.zeros(page).unwrap();
            }
        });
        let report = repaired(end);
        assert_eq!(missing_tables(&report), ["messages"]);
        assert_eq!(report.missing[0].rows.len(), 1);
    }
}

#[test]
fn a_page_that_the_disk_cant_read_counts_as_lost() {
    let folder = fresh();
    let mut damager = Damager::new(&folder.store(), 13).unwrap();
    // Zeros in the middle of a long value would pass for content.
    let page = damager.any_page_of("messages", PageUse::Overflow).unwrap();
    make_unreadable(&folder.store(), damager.bytes_of(page));
    let end = crate::sample::repair(&folder.store());
    let report = repaired(end);
    assert_eq!(missing_tables(&report), ["messages"]);
    assert_eq!(report.missing[0].rows.len(), 1);
}

#[test]
fn two_pages_of_one_table_that_are_swapped_are_found() {
    let (_folder, end) = damaged(14, |damager| {
        let leaves = damager.pages_of("tasks", PageUse::Leaf);
        damager.swap(leaves[1], leaves[4]).unwrap();
    });
    let report = repaired(end);
    assert_eq!(missing_tables(&report), ["tasks"]);
}

#[test]
#[cfg(target_os = "linux")]
fn a_file_system_that_cant_share_blocks_gets_a_plain_copy() {
    // `/dev/shm` is in memory and can't clone. The other tests use whatever the
    // temporary directory is on.
    let folder = crate::sample::fresh_in(Folder::below(std::path::Path::new("/dev/shm")));
    let mut damager = Damager::new(&folder.store(), 16).unwrap();
    let page = damager.any_page_of("tasks", PageUse::Leaf).unwrap();
    damager.noise(page).unwrap();
    let (end, wrong) = repair_and_compare(&folder.store(), healthy());
    assert_eq!(wrong, [""; 0]);
    assert_eq!(missing_tables(&repaired(end)), ["tasks"]);
}

#[test]
fn damage_in_the_list_of_free_pages_costs_nothing() {
    let (_folder, end) = damaged(15, |damager| {
        let page = damager.any_page_of("", PageUse::Free).unwrap();
        damager.noise(page).unwrap();
    });
    match end {
        RepairEnd::NotDamaged => {}
        RepairEnd::Repaired(report) => assert_eq!(report.missing, []),
        other => assert_eq!(refused(other).0, refusal::PROMISE_IN_DOUBT),
    }
}

#[test]
fn a_live_page_in_the_list_of_free_pages_is_told() {
    // Either the list is wrong, or the table leads to a page that it gave up.
    let (_folder, end) = damaged(17, |damager| {
        let number = |page: &[u8], at: usize| {
            u32::from_be_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]])
        };
        let trunk = number(&damager.read(1).unwrap(), 32);
        let mut list = damager.read(trunk).unwrap();
        assert!(number(&list, 4) > 0, "the test needs a page in the list");
        let live = damager.any_page_of("messages", PageUse::Leaf).unwrap();
        list[8..12].copy_from_slice(&live.to_be_bytes());
        damager.write(trunk, &list).unwrap();
    });
    // The page that is no longer in the list still has rows that were deleted.
    // They have numbers that a promise table has, too, and could be newer.
    assert_eq!(refused(end).0, refusal::PROMISE_IN_DOUBT);
}

#[test]
fn random_damage_of_a_single_page_never_changes_a_row_unnoticed() {
    healthy();
    random_damage(220, fresh, healthy());
}

#[test]
fn random_damage_in_a_database_with_small_pages_and_maps_is_noticed_too() {
    random_damage(40, fresh_other, &other_format().1);
}

/// Damage a page of a fresh database, repair it and compare, again and again.
fn random_damage(runs: u64, fresh: fn() -> Folder, healthy: &Contents) {
    // More of them on request, for a longer search.
    let runs = std::env::var("CORTEXKIT_STORE_REPAIR_RUNS")
        .ok()
        .and_then(|runs| runs.parse().ok())
        .unwrap_or(runs);
    let ends: Mutex<BTreeMap<String, usize>> = Mutex::default();
    let failures: Mutex<Vec<String>> = Mutex::default();
    let next = std::sync::atomic::AtomicU64::new(0);
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if seed >= runs {
                    return;
                }
                let folder = fresh();
                let mut damager = Damager::new(&folder.store(), seed).unwrap();
                let mut random = Random::new(seed ^ 0x5eed);
                let place = random.below(damager.pages.len());
                let facts = damager.pages[place].clone();
                let mut swapped = None;
                let kind = match random.below(5) {
                    // The README says that zeros in the last part of a long value
                    // can't be told from what was there.
                    0 if facts.usage != PageUse::Overflow
                        || !damager.is_last_part(facts.page).unwrap() =>
                    {
                        damager.zeros(facts.page).unwrap();
                        "zeros"
                    }
                    4 => {
                        let other = random.below(damager.pages.len());
                        let mut other = damager.pages[other].clone();
                        // A part of a long value that has changed places with one of
                        // another, or with a freed page that still has its old
                        // content, can't be told from what was there. The README
                        // says so.
                        let no_trace = |page: &PageFacts| {
                            matches!(page.usage, PageUse::Overflow | PageUse::Free)
                        };
                        if no_trace(&facts) && no_trace(&other) {
                            other = damager.pages[0].clone();
                        }
                        damager.swap(facts.page, other.page).unwrap();
                        swapped = Some(other);
                        "swap"
                    }
                    1 if matches!(facts.usage, PageUse::Leaf | PageUse::Inner) => {
                        damager.wrong_cell_pointer(facts.page).unwrap();
                        "cell pointer"
                    }
                    2 if facts.usage == PageUse::Inner => {
                        let other = random.below(damager.pages.len()) as u32 + 1;
                        damager.wrong_child(facts.page, other).unwrap();
                        "wrong child"
                    }
                    _ => {
                        damager.noise(facts.page).unwrap();
                        "noise"
                    }
                };
                let (end, wrong) = repair_and_compare(&folder.store(), healthy);
                let end = match end {
                    RepairEnd::NotRepairable(refusal) => format!("refused: {}", refusal.code),
                    RepairEnd::Repaired(_) => "repaired".into(),
                    other => format!("{other:?}"),
                };
                if !wrong.is_empty() {
                    failures.lock().unwrap().push(format!(
                        "seed {seed}, {kind} in {facts:?} {swapped:?}: {end}: {wrong:#?}"
                    ));
                }
                *ends.lock().unwrap().entry(end).or_default() += 1;
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    let ends = ends.into_inner().unwrap();
    println!("{ends:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // The rules and the damage are such that most of it can be repaired.
    assert!(ends["repaired"] > runs as usize / 2, "{ends:?}");
}
