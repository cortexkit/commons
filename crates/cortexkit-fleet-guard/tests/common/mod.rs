//! A small module that uses the guard, with keys and records to try it on.
//!
//! The module is a made-up tool shed. It guards two kinds of things: the tools of a package,
//! and folders. All keys, ids and names are made up, too.
#![allow(dead_code)]

use std::{cell::Cell, collections::BTreeMap};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_fleet_guard::{
    cingulate_grant::{
        canonicalize, AccessRequest, Action, Decision, DenyAction, DenyComputers, DenyHolder,
        DenyInput, DenyPayload, DenyRowInput, DenySubject, Effect, GrantInput, GrantPayload, Group,
        Holder, RequestedSubject, Resource, ResourceKind, RowInput, Subject, SubjectKind,
    },
    cortexkit_fleet_records::{
        encode_container, encode_list_container, fingerprint, list_signing_input, signing_input,
        Computers, Deny, DenyLift, DeviceKey, Grant as GrantRecord, KeyBook, LiftedDeny,
        Record as WireRecord, Revoke, Signer,
    },
    AnswerState, Cancel, DeniesKept, Env, Forbid, Grant, Guard, InEffect, Mark, Record,
    RecordToSign, Review, Rules, Scope, State, Step, Tap,
};
use ed25519_dalek::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{json, Value};

pub const HERE: &str = "0000000000000000000000000000000a";
pub const ELSEWHERE: &str = "0000000000000000000000000000000b";
pub const FLEET: &str = "fleet-one";
pub const OTHER_FLEET: &str = "fleet-two";
pub const NOW: u64 = 1_800_000_000_000;
pub const DAY: u64 = 86_400_000;
pub const HAMMER: &str = "@example/hammer";
pub const SAW: &str = "@example/saw";

/// Another id for every number, in the form that records need.
pub fn id(number: u64) -> String {
    format!("{number:032x}")
}

/// The number that an id was made from.
pub fn number(id: &str) -> u64 {
    u64::from_str_radix(id, 16).unwrap()
}

/// A fixed sequence of choices so a failure in a generated case can be repeated.
pub fn picker(mut seed: u64) -> impl FnMut(u64) -> u64 {
    move |below| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    }
}

// --- the module's own half ---

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Definition {
    pub definition_digest: String,
    pub label: String,
}

/// What the tool shed knows. A test changes it to play an installation or an update.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct ToolShed {
    pub installed: Vec<String>,
    pub actions: BTreeMap<String, Definition>,
}

impl ToolShed {
    pub fn new() -> Self {
        let actions = [
            action("tool.look"),
            action("tool.use"),
            action("folder.open"),
        ]
        .into_iter()
        .map(|action| {
            (
                action.id,
                Definition {
                    definition_digest: action.definition_digest,
                    label: action.label,
                },
            )
        })
        .collect();
        Self {
            installed: vec![HAMMER.into(), SAW.into()],
            actions,
        }
    }
}

impl Rules for ToolShed {
    const ISSUER: &'static str = "toolshed";

    fn review(&self, grant: &Grant) -> Review {
        for row in grant.payload().rows() {
            match (row.subject().kind, row.resource().map(|r| r.kind)) {
                (SubjectKind::Package, None) => {
                    if !self.installed.contains(&row.subject().id) {
                        return Review::NotYet("package_not_installed");
                    }
                }
                (SubjectKind::Ability, Some(ResourceKind::Folder)) => {}
                _ => return Review::Never("row_unknown"),
            }
            for action in row.actions() {
                match self.actions.get(&action.id) {
                    Some(known) if known.definition_digest != action.definition_digest => {
                        return Review::NotYet("definition_unknown")
                    }
                    Some(known) if known.label != action.label => {
                        return Review::Never("display_mismatch")
                    }
                    Some(_) => {}
                    None => return Review::NotYet("definition_unknown"),
                }
            }
        }
        Review::Known
    }
}

pub fn action(id: &str) -> Action {
    let (label, effect) = match id {
        "tool.look" => ("Look at the tool", Effect::Read),
        "tool.use" => ("Use the tool", Effect::Change),
        "folder.open" => ("Open the folder", Effect::Read),
        _ => ("Do something new", Effect::Change),
    };
    Action {
        id: id.into(),
        definition_digest: fingerprint(id.as_bytes()),
        label: label.into(),
        effect,
    }
}

/// A row of the first kind: an agent may do things with a package's tools.
pub fn tools(package: &str, actions: &[&str]) -> RowInput {
    RowInput {
        holder: Holder::Agent {
            agent_id: "agent_example".into(),
            workers: None,
        },
        subject: Subject {
            kind: SubjectKind::Package,
            id: package.into(),
            destination: None,
        },
        resource: None,
        actions: actions.iter().map(|id| action(id)).collect(),
        groups: Vec::new(),
        methods: None,
    }
}

/// A row of the second kind: an agent may open a folder.
pub fn folder(path: &str) -> RowInput {
    RowInput {
        subject: Subject {
            kind: SubjectKind::Ability,
            id: "folders".into(),
            destination: None,
        },
        resource: Some(Resource {
            kind: ResourceKind::Folder,
            key: path.into(),
            label: "A folder".into(),
        }),
        ..tools(HAMMER, &["folder.open"])
    }
}

pub fn group() -> Group {
    Group {
        id: "tools.all".into(),
        digest: fingerprint(b"tools.all"),
        label: "Everything with the tool".into(),
        effect: Effect::Change,
    }
}

// --- keys and records ---

pub fn phone() -> SigningKey {
    SigningKey::from_slice(&[7; 32]).unwrap()
}

pub fn lost_phone() -> SigningKey {
    SigningKey::from_slice(&[8; 32]).unwrap()
}

/// The phone's second key, which signs after a tap.
pub fn tap_key() -> SigningKey {
    SigningKey::from_slice(&[6; 32]).unwrap()
}

pub fn public_key(key: &SigningKey) -> Vec<u8> {
    key.verifying_key()
        .to_encoded_point(false)
        .as_bytes()
        .to_vec()
}

pub fn device(key: &SigningKey) -> Signer {
    Signer::Device {
        fingerprint: fingerprint(&public_key(key)),
    }
}

pub fn computer_key() -> ed25519_dalek::SigningKey {
    ed25519_dalek::SigningKey::from_bytes(&[9; 32])
}

#[derive(Clone, Default)]
pub struct Book {
    pub devices: BTreeMap<String, DeviceKey>,
    pub tap_devices: BTreeMap<String, DeviceKey>,
    pub computers: BTreeMap<String, Vec<[u8; 32]>>,
}

impl Book {
    pub fn new() -> Self {
        let mut book = Self::default();
        book.register(&phone());
        book.register_tap(&tap_key());
        book.computers
            .insert(HERE.into(), vec![computer_key().verifying_key().to_bytes()]);
        book
    }

    /// Knows the phone's second key and no other.
    pub fn taps_only() -> Self {
        let mut book = Self::default();
        book.register_tap(&tap_key());
        book
    }

    pub fn register(&mut self, key: &SigningKey) {
        self.devices.extend([registered(key)]);
    }

    pub fn register_tap(&mut self, key: &SigningKey) {
        self.tap_devices.extend([registered(key)]);
    }
}

fn registered(key: &SigningKey) -> (String, DeviceKey) {
    let public_key = public_key(key);
    let key = DeviceKey {
        public_key: public_key.clone(),
        registered_at_ms: 1,
        removed_after: None,
    };
    (fingerprint(&public_key), key)
}

impl KeyBook for Book {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        self.devices.get(fingerprint).cloned()
    }
    fn tap_device(&self, fingerprint: &str) -> Option<DeviceKey> {
        self.tap_devices.get(fingerprint).cloned()
    }
    fn computer(&self, box_id: &str) -> Vec<[u8; 32]> {
        self.computers.get(box_id).cloned().unwrap_or_default()
    }
}

/// Describes a grant; every member can be changed before it's signed.
#[derive(Clone)]
pub struct GrantSpec {
    pub id: String,
    pub issuer: String,
    pub fleet_id: String,
    pub computers: Vec<String>,
    pub rows: Vec<RowInput>,
    pub replaces: Vec<String>,
    pub issued_at_ms: u64,
    pub deliver_until_ms: u64,
    pub expires_at_ms: Option<u64>,
}

impl GrantSpec {
    pub fn new(number: u64, rows: Vec<RowInput>) -> Self {
        Self {
            id: id(number),
            issuer: ToolShed::ISSUER.into(),
            fleet_id: FLEET.into(),
            computers: vec![HERE.into(), ELSEWHERE.into()],
            rows,
            replaces: Vec::new(),
            issued_at_ms: NOW - 1_000 + number % 1_000,
            deliver_until_ms: NOW + DAY,
            expires_at_ms: None,
        }
    }

    pub fn replacing(mut self, numbers: &[u64]) -> Self {
        self.replaces = numbers.iter().map(|&number| id(number)).collect();
        self
    }

    pub fn expiring(mut self, at_ms: u64) -> Self {
        self.expires_at_ms = Some(at_ms);
        self
    }

    pub fn in_fleet(mut self, fleet: &str) -> Self {
        self.fleet_id = fleet.into();
        self
    }

    pub fn parts(&self) -> (WireRecord, Vec<u8>) {
        let payload = GrantPayload::encode(
            GrantInput {
                grant_id: self.id.clone(),
                issuer: self.issuer.clone(),
                decision: Decision::Use,
                rows: self.rows.clone(),
                computers: self.computers.clone(),
                expires_at_ms: self.expires_at_ms.map(|ms| ms as i64),
                replaces: self.replaces.clone(),
            },
            self.issued_at_ms as i64,
        )
        .unwrap();
        let record = WireRecord::Grant(GrantRecord {
            id: self.id.clone(),
            fleet_id: self.fleet_id.clone(),
            issuer: self.issuer.clone(),
            computers: Computers::Listed(self.computers.clone()),
            payload_digest: payload.payload_digest(),
            issued_at_ms: self.issued_at_ms,
            deliver_until_ms: self.deliver_until_ms,
        });
        (record, payload.canonical_bytes().to_vec())
    }

    pub fn sign(&self) -> Vec<u8> {
        self.sign_with(&phone())
    }

    pub fn sign_with(&self, key: &SigningKey) -> Vec<u8> {
        let (record, payload) = self.parts();
        by_device(&record, key, Some(&payload))
    }

    /// Signed after a tap, without a check of the person.
    pub fn tap(&self) -> Vec<u8> {
        self.sign_with(&tap_key())
    }

    /// Has the right shape, and a signature that no key made.
    pub fn unsigned(&self) -> Vec<u8> {
        let (record, payload) = self.parts();
        encode_container(&record, &device(&phone()), &[0], Some(&payload)).unwrap()
    }
}

pub fn by_device(record: &WireRecord, key: &SigningKey, payload: Option<&[u8]>) -> Vec<u8> {
    let signer = device(key);
    let signature: Signature = key.sign(&signing_input(record, &signer));
    encode_container(record, &signer, signature.to_der().as_bytes(), payload).unwrap()
}

/// One signature of the phone over all of these grants, and a container for each.
pub fn sign_card(grants: &[GrantSpec]) -> Vec<Vec<u8>> {
    sign_card_with(grants, &phone())
}

pub fn sign_card_with(grants: &[GrantSpec], key: &SigningKey) -> Vec<Vec<u8>> {
    let parts: Vec<_> = grants.iter().map(GrantSpec::parts).collect();
    let mut digests: Vec<_> = parts
        .iter()
        .map(|(record, _)| record.canonical_digest().unwrap())
        .collect();
    digests.sort();
    let signer = device(key);
    let signature: Signature = key.sign(&list_signing_input(&digests, &signer).unwrap());
    parts
        .iter()
        .map(|(record, payload)| {
            encode_list_container(
                record,
                &signer,
                &digests,
                signature.to_der().as_bytes(),
                Some(payload),
            )
            .unwrap()
        })
        .collect()
}

pub fn removal_record(number: u64, cancels: Vec<Cancel>, issued_at_ms: u64) -> WireRecord {
    WireRecord::Revoke(Revoke {
        id: id(number),
        fleet_id: FLEET.into(),
        issuer: ToolShed::ISSUER.into(),
        computers: Computers::Fleet,
        cancels,
        issued_at_ms,
    })
}

pub fn removal(number: u64, cancels: Vec<Cancel>, issued_at_ms: u64) -> Vec<u8> {
    by_device(
        &removal_record(number, cancels, issued_at_ms),
        &phone(),
        None,
    )
}

/// Signs an own removal or deny the way this computer's carrier does.
pub fn by_computer(own: &RecordToSign) -> Vec<u8> {
    let record = WireRecord::decode(&own.record).unwrap();
    signed_here(&record, own.payload.as_deref())
}

pub fn signed_here(record: &WireRecord, payload: Option<&[u8]>) -> Vec<u8> {
    let signer = Signer::Computer {
        box_id: HERE.into(),
    };
    let signature = computer_key().sign(&signing_input(record, &signer));
    encode_container(record, &signer, &signature.to_bytes(), payload).unwrap()
}

/// Describes a deny; every member can be changed before it's signed.
#[derive(Clone)]
pub struct DenySpec {
    pub id: String,
    pub issuer: String,
    pub fleet_id: String,
    pub computers: Computers,
    pub rows: Vec<DenyRowInput>,
    pub issued_at_ms: u64,
    /// Changes the payload to something that `DenyPayload` doesn't write.
    pub edit: Option<fn(&mut Value)>,
}

impl DenySpec {
    pub fn new(number: u64, rows: Vec<DenyRowInput>) -> Self {
        Self {
            id: id(number),
            issuer: ToolShed::ISSUER.into(),
            fleet_id: FLEET.into(),
            computers: Computers::Fleet,
            rows,
            issued_at_ms: NOW - 1_000 + number % 1_000,
            edit: None,
        }
    }

    /// A deny from a later version: it names a kind of resource that nobody here knows.
    pub fn unread(number: u64) -> Self {
        Self::new(number, vec![no_folder("/work")]).edited(|payload| {
            payload["rows"][0]["resource"]["kind"] = "calendar".into();
        })
    }

    pub fn edited(mut self, edit: fn(&mut Value)) -> Self {
        self.edit = Some(edit);
        self
    }

    pub fn dated(mut self, at_ms: u64) -> Self {
        self.issued_at_ms = at_ms;
        self
    }

    pub fn payload(&self) -> Vec<u8> {
        let payload = DenyPayload::encode(DenyInput {
            deny_id: self.id.clone(),
            issuer: self.issuer.clone(),
            computers: match &self.computers {
                Computers::Listed(ids) => DenyComputers::Listed(ids.clone()),
                Computers::Fleet => DenyComputers::Fleet,
            },
            rows: self.rows.clone(),
        })
        .unwrap();
        let Some(edit) = self.edit else {
            return payload.canonical_bytes().to_vec();
        };
        let mut value = serde_json::from_slice(payload.canonical_bytes()).unwrap();
        edit(&mut value);
        canonicalize(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    pub fn parts(&self) -> (WireRecord, Vec<u8>) {
        let payload = self.payload();
        (self.record_for(&payload), payload)
    }

    /// The record that carries exactly these bytes as its payload.
    pub fn record_for(&self, payload: &[u8]) -> WireRecord {
        WireRecord::Deny(Deny {
            id: self.id.clone(),
            fleet_id: self.fleet_id.clone(),
            issuer: self.issuer.clone(),
            computers: self.computers.clone(),
            payload_digest: fingerprint(payload),
            issued_at_ms: self.issued_at_ms,
        })
    }

    pub fn sign(&self) -> Vec<u8> {
        self.sign_with(&phone())
    }

    pub fn sign_with(&self, key: &SigningKey) -> Vec<u8> {
        let (record, payload) = self.parts();
        by_device(&record, key, Some(&payload))
    }

    pub fn sign_here(&self) -> Vec<u8> {
        let (record, payload) = self.parts();
        signed_here(&record, Some(&payload))
    }

    /// Has the right shape, and a signature that no key made.
    pub fn unsigned(&self) -> Vec<u8> {
        let (record, payload) = self.parts();
        encode_container(&record, &device(&phone()), &[0], Some(&payload)).unwrap()
    }

    /// The entry of a lift that ends this deny.
    pub fn named(&self) -> LiftedDeny {
        LiftedDeny {
            deny_id: self.id.clone(),
            deny_digest: self.parts().0.canonical_digest().unwrap(),
        }
    }
}

pub fn lift_record(number: u64, lifts: Vec<LiftedDeny>, issued_at_ms: u64) -> WireRecord {
    WireRecord::DenyLift(DenyLift {
        id: id(number),
        fleet_id: FLEET.into(),
        issuer: ToolShed::ISSUER.into(),
        computers: Computers::Fleet,
        lifts,
        issued_at_ms,
    })
}

/// A lift of these denies, in ascending order of their numbers, signed by the phone.
pub fn lift(number: u64, denies: &[&DenySpec], issued_at_ms: u64) -> Vec<u8> {
    let lifts = denies.iter().map(|deny| deny.named()).collect();
    by_device(&lift_record(number, lifts, issued_at_ms), &phone(), None)
}

/// No agent may do these things with a package's tools. `None` stands for everything.
pub fn no_tools(package: &str, actions: Option<&[&str]>) -> DenyRowInput {
    DenyRowInput {
        holder: DenyHolder::EveryAgent,
        subject: DenySubject {
            kind: SubjectKind::Package,
            id: package.into(),
        },
        resource: None,
        actions: actions.map(|ids| {
            ids.iter()
                .map(|id| DenyAction {
                    id: (*id).into(),
                    label: action(id).label,
                })
                .collect()
        }),
    }
}

/// No agent may do anything with a folder.
pub fn no_folder(path: &str) -> DenyRowInput {
    DenyRowInput {
        subject: DenySubject {
            kind: SubjectKind::Ability,
            id: "folders".into(),
        },
        resource: folder(path).resource,
        ..no_tools(HAMMER, None)
    }
}

/// An agent is about to do something with a package's tool.
pub fn using<'a>(package: &'a str, action_id: &'a str) -> AccessRequest<'a> {
    AccessRequest {
        agent_id: "agent_example",
        project_root: Some("/work"),
        subject: RequestedSubject {
            kind: SubjectKind::Package,
            id: package,
        },
        resource: None,
        action_id,
    }
}

pub fn whole_grant(number: u64) -> Cancel {
    Cancel::Grant {
        grant_id: id(number),
        row_key: None,
        action_id: None,
    }
}

pub fn whole_subject(package: &str) -> Cancel {
    Cancel::Subject {
        subject: format!("package:{package}"),
        row_key: None,
        action_id: None,
    }
}

pub fn row_key(package: &str) -> String {
    format!("agent:agent_example|package:{package}|*")
}

/// Changes one character of the signature, so that everything but the signature stays good.
pub fn forged(container: &[u8]) -> Vec<u8> {
    let mut value: Value = serde_json::from_slice(container).unwrap();
    let mut signature = URL_SAFE_NO_PAD
        .decode(value["signature"].as_str().unwrap())
        .unwrap();
    *signature.last_mut().unwrap() ^= 1;
    value["signature"] = URL_SAFE_NO_PAD.encode(signature).into();
    serde_json::to_vec(&value).unwrap()
}

// --- a module at work ---

/// A module with its store and its mark file. Each step is saved the way the README says.
#[derive(Clone)]
pub struct Module {
    pub guard: Guard<ToolShed>,
    pub fleet: Option<String>,
    pub keys: Option<Book>,
    pub now: u64,
    /// The computer's setting for permissions that a person gave with a tap.
    pub tap: Tap,
    pub state: State,
    pub in_effect: InEffect,
    pub mark_file: Option<Mark>,
    pub random: Cell<u64>,
}

impl Module {
    /// Started for the first time and caught up.
    pub fn new() -> Self {
        let mut module = Self::never_started();
        module.start();
        module.caught_up(Some(FLEET));
        module
    }

    pub fn never_started() -> Self {
        Self {
            guard: Guard::new(ToolShed::new()),
            fleet: Some(FLEET.into()),
            keys: Some(Book::new()),
            now: NOW,
            tap: Tap::Unknown,
            state: State::default(),
            in_effect: InEffect::default(),
            mark_file: None,
            random: Cell::new(0xf000),
        }
    }

    pub fn env(&self) -> Env<'_> {
        let mut env = Env::new(
            self.fleet.as_deref(),
            HERE,
            self.keys.as_ref().map(|book| book as &dyn KeyBook),
            self.now,
        );
        env.tap = self.tap;
        env
    }

    /// Counts instead of drawing numbers, so that a test knows them.
    pub fn random(&self) -> impl FnMut(&mut [u8]) + '_ {
        |bytes| {
            self.random.set(self.random.get() + 1);
            bytes.fill(0);
            bytes[8..16].copy_from_slice(&self.random.get().to_be_bytes());
        }
    }

    pub fn save<T>(&mut self, step: Step<T>) -> (Vec<Told>, T) {
        if let Some(state) = step.state {
            assert_ne!(state, self.state, "nothing to save");
            self.state = state;
            self.mark_file = self.state.mark();
        }
        if let Some(in_effect) = step.in_effect {
            self.in_effect = in_effect;
        }
        (step.answers.iter().map(Told::of).collect(), step.reply)
    }

    pub fn deliver(&mut self, container: &[u8]) -> Vec<Told> {
        let step = self
            .guard
            .record_deliver(&self.state, container, &self.env())
            .unwrap();
        self.save(step).0
    }

    pub fn refuses(&self, container: &[u8]) -> &'static str {
        self.guard
            .record_deliver(&self.state, container, &self.env())
            .unwrap_err()
            .code()
    }

    pub fn recheck(&mut self) -> Vec<Told> {
        let step = self.guard.recheck(&self.state, &self.env());
        self.save(step).0
    }

    pub fn caught_up(&mut self, fleet_id: Option<&str>) {
        let step = self
            .guard
            .records_caught_up(&self.state, 1, fleet_id, &self.env())
            .unwrap();
        self.save(step);
    }

    pub fn remove(&mut self, what: Vec<Cancel>) -> (Vec<Told>, String) {
        let step = self
            .guard
            .remove(
                &self.state,
                what,
                cortexkit_fleet_guard::Scope::Fleet,
                &self.env(),
                &mut self.random(),
            )
            .unwrap();
        self.save(step)
    }

    pub fn forbid(&mut self, rows: Vec<DenyRowInput>) -> (Vec<Told>, String) {
        let no = Forbid {
            rows,
            scope: Scope::Fleet,
        };
        let step = self
            .guard
            .forbid(&self.state, no, &self.env(), &mut self.random())
            .unwrap();
        self.save(step)
    }

    pub fn to_sign(&self) -> Vec<RecordToSign> {
        self.guard.records_to_sign(&self.state, &self.env())
    }

    pub fn denies_kept(&self, fleet: &str) -> DeniesKept {
        self.guard.denies_kept(&self.state, fleet, &self.env())
    }

    /// The numbers of the denies in force that can be read.
    pub fn denies(&self) -> Vec<u64> {
        self.in_effect
            .denies
            .iter()
            .map(|d| number(&d.id))
            .collect()
    }

    pub fn unread(&self) -> Vec<u64> {
        self.in_effect
            .unread_denies
            .iter()
            .map(|id| number(id))
            .collect()
    }

    pub fn denied(&self, request: &AccessRequest<'_>) -> Option<u64> {
        self.in_effect.denied(request).map(|deny| number(&deny.id))
    }

    /// From now on the key book says that the phone was removed at this time, with both its keys.
    pub fn lose_phone(&mut self, removed_at_ms: u64) {
        let book = self.keys.as_mut().unwrap();
        for (keys, key) in [
            (&mut book.devices, phone()),
            (&mut book.tap_devices, tap_key()),
        ] {
            let key = fingerprint(&public_key(&key));
            keys.get_mut(&key).unwrap().removed_after = Some(removed_at_ms);
        }
    }

    /// The person changes the computer's setting.
    pub fn set_tap(&mut self, tap: Tap) -> Vec<Told> {
        self.tap = tap;
        self.recheck()
    }

    /// The number in the saved state.
    pub fn format(&self) -> u64 {
        serde_json::to_value(&self.state).unwrap()["format"]
            .as_u64()
            .unwrap()
    }

    /// What happens when the process starts, with whatever lies in the store and beside it.
    pub fn start(&mut self) -> Vec<Told> {
        let step = self.guard.opened(
            &self.state,
            self.mark_file.as_ref(),
            &self.env(),
            &mut self.random(),
        );
        self.save(step).0
    }

    /// Ends the process and starts it again from what was saved.
    pub fn restart(&mut self) -> Vec<Told> {
        self.state = reload(&self.state);
        self.start()
    }

    /// The current answer about every record, whether or not somebody has heard it.
    pub fn all_answers(&self) -> Vec<Told> {
        let mut value = serde_json::to_value(&self.state).unwrap();
        for record in value["records"].as_array_mut().unwrap() {
            record.as_object_mut().unwrap().remove("answered");
        }
        let state: State = serde_json::from_value(value).unwrap();
        self.guard
            .recheck(&state, &self.env())
            .answers
            .iter()
            .map(Told::of)
            .collect()
    }

    pub fn record(&self, number: u64) -> Option<Record> {
        self.guard.record(&self.state, &id(number), &self.env())
    }

    /// Record number, reason, and whether its signature was checked.
    pub fn waiting(&self) -> Vec<(u64, String, bool)> {
        self.guard
            .waiting(&self.state, &self.env())
            .into_iter()
            .map(|entry| {
                let number = u64::from_str_radix(&entry.id, 16).unwrap();
                (number, entry.reason, entry.proven)
            })
            .collect()
    }

    /// `<row key> <action>`, with a mark for paused ones.
    pub fn allowed(&self) -> Vec<String> {
        self.in_effect
            .rows
            .iter()
            .flat_map(|row| {
                row.actions.iter().map(|action| {
                    let paused = if row.paused { " (paused)" } else { "" };
                    format!("{} {}{paused}", row.row_key, action.id)
                })
            })
            .collect()
    }

    pub fn held(&self) -> Vec<Vec<u8>> {
        let mut all = Vec::new();
        let mut cursor = None;
        loop {
            let limit = cortexkit_fleet_guard::PageLimit {
                containers: 2,
                bytes: usize::MAX,
            };
            let page = self
                .guard
                .records_held(&self.state, cursor.as_deref(), limit, &self.env())
                .unwrap();
            all.extend(page.containers);
            cursor = page.next_cursor;
            if cursor.is_none() {
                return all;
            }
        }
    }
}

pub fn reload(state: &State) -> State {
    let restored: State = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    assert_eq!(&restored, state, "a state has to survive being saved");
    restored
}

/// An answer in a form that is short to compare: record number, state, reason or replacement.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Told(pub u64, pub String);

impl Told {
    pub fn of(answer: &cortexkit_fleet_guard::Answer) -> Self {
        let number = u64::from_str_radix(&answer.record_id[16..], 16).unwrap();
        let mut text = serde_json::to_value(answer.state)
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        if let Some(reason) = &answer.reason {
            text += &format!(": {reason}");
        }
        if let Some(by) = &answer.superseded_by {
            text += &format!(" by {}", u64::from_str_radix(&by[16..], 16).unwrap());
        }
        Self(number, text)
    }
}

pub fn told(number: u64, text: &str) -> Told {
    Told(number, text.into())
}

pub fn answer_state(answer: &str) -> AnswerState {
    serde_json::from_value(json!(answer)).unwrap()
}

/// A saved state with these containers in it, written by hand. It takes no signatures, so a
/// test can have thousands of records.
pub fn saved(entries: &[(&str, &[u8])]) -> State {
    let new = |container: &[u8]| {
        let value: Value = serde_json::from_slice(container).unwrap();
        value["record"]["kind"]
            .as_str()
            .unwrap()
            .starts_with("fleet-deny")
    };
    let format = if entries.iter().any(|(_, container)| new(container)) {
        2
    } else {
        1
    };
    let records: Vec<Value> = entries
        .iter()
        .enumerate()
        .map(|(arrival, (phase, container))| {
            let phase = match *phase {
                "signer_unknown" => json!({"unsettled": "signer_unknown"}),
                phase => json!(phase),
            };
            json!({
                "phase": phase,
                "containers": [{
                    "arrival": arrival,
                    "container": std::str::from_utf8(container).unwrap(),
                }],
            })
        })
        .collect();
    serde_json::from_value(json!({
        "format": format,
        "next_arrival": entries.len(),
        "caught_up": FLEET,
        "records": records,
        "own_removals": [],
    }))
    .unwrap()
}
