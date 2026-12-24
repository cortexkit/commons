//! Permissions for emails and websites, through every step from the card to the removal.

mod common;

use common::*;
use cortexkit_fleet_guard::{
    cingulate_grant::{resource_label, Resource, ResourceKind, RowInput, Subject, SubjectKind},
    cortexkit_fleet_records::Record,
    Cancel, Draft, Grant, Guard, InEffect, Refusal, Review, Rules, Scope, State,
};

const EMAILS: [&str; 3] = ["exact:anna@example.com", "domain:example.com", "anyone"];
const WEBSITES: [&str; 3] = [
    "site:https://www.example.com",
    "domain:example.com",
    "public",
];

/// A made-up module that lets agents write emails and open websites.
struct Desk;

impl Rules for Desk {
    const ISSUER: &'static str = "desk";

    fn review(&self, grant: &Grant) -> Review {
        for row in grant.payload().rows() {
            match row.resource().map(|resource| resource.kind) {
                Some(ResourceKind::Email | ResourceKind::Website) => {}
                _ => return Review::Never("row_unknown"),
            }
        }
        Review::Known
    }
}

fn row(kind: ResourceKind, key: &str) -> RowInput {
    let (ability, action) = match kind {
        ResourceKind::Email => ("mail", "mail.send"),
        _ => ("browser", "page.open"),
    };
    RowInput {
        subject: Subject {
            kind: SubjectKind::Ability,
            id: ability.into(),
            destination: None,
        },
        resource: Some(Resource {
            kind,
            key: key.into(),
            label: resource_label(kind, key).unwrap(),
        }),
        ..tools(HAMMER, &[action])
    }
}

/// The keys that are in effect, without the order that the row keys give them.
fn keys(in_effect: &InEffect) -> Vec<&str> {
    let mut keys: Vec<_> = in_effect
        .rows
        .iter()
        .map(|row| row.resource.as_ref().unwrap().key.as_str())
        .collect();
    keys.sort();
    keys
}

#[test]
fn permissions_for_emails_and_websites_go_all_the_way() {
    let guard = Guard::new(Desk);
    let module = Module::new();
    let env = module.env();
    for (kind, name, all) in [
        (
            ResourceKind::Email,
            "agent:agent_example|ability:mail|email",
            EMAILS,
        ),
        (
            ResourceKind::Website,
            "agent:agent_example|ability:browser|website",
            WEBSITES,
        ),
    ] {
        let mut state = State::default();
        let mut row_keys = Vec::new();
        for key in all {
            let draft = Draft::new(vec![row(kind, key)], vec![HERE.into()], Vec::new());
            let prepared = guard.prepare(draft, &env, &mut module.random()).unwrap();
            let record = Record::decode(&prepared.record).unwrap();
            let container = by_device(&record, &phone(), Some(&prepared.payload));
            let step = guard.record_deliver(&state, &container, &env).unwrap();
            assert!(step
                .answers
                .iter()
                .all(|a| a.state == answer_state("applied")));
            state = reload(&step.state.unwrap());

            let in_effect = step.in_effect.unwrap();
            let given = in_effect
                .rows
                .iter()
                .find(|row| row.grants[0].id == prepared.id)
                .unwrap();
            assert_eq!(given.row_key, format!("{name}:{key}"));
            assert_eq!(given.resource, row(kind, key).resource);
            row_keys.push(given.row_key.clone());
            let held = guard.record(&state, &prepared.id, &env).unwrap();
            assert_eq!(held.container, container);
        }
        assert_eq!(guard.waiting(&state, &env), []);

        // Each removal takes exactly its own row, although the wider ones contain it.
        let mut left = all.to_vec();
        left.sort();
        for (key, row_key) in all.into_iter().zip(row_keys) {
            let subject = row(kind, key).subject;
            let cancel = Cancel::Subject {
                subject: format!("{}:{}", subject.kind.as_str(), subject.id),
                row_key: Some(row_key),
                action_id: None,
            };
            // The grants are as old as the removal here, and one by its subject reaches only
            // older ones.
            let mut later = env;
            later.now_ms += 1;
            let step = guard
                .remove(
                    &state,
                    vec![cancel],
                    Scope::Fleet,
                    &later,
                    &mut module.random(),
                )
                .unwrap();
            left.retain(|other| *other != key);
            assert_eq!(keys(&step.in_effect.unwrap()), left);
            state = step.state.unwrap();
        }
    }
}

#[test]
fn a_card_takes_only_the_words_that_belong_to_the_key() {
    let module = Module::new();
    let mut row = row(ResourceKind::Website, "domain:example.com");
    row.resource.as_mut().unwrap().label = "example.com".into();
    let draft = Draft::new(vec![row], vec![HERE.into()], Vec::new());
    assert_eq!(
        Guard::new(Desk).prepare(draft, &module.env(), &mut module.random()),
        Err(Refusal::GrantInvalid {
            field: "rows[0].resource.label".into()
        })
    );
}
