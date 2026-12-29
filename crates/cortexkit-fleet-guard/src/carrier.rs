use std::{
    collections::{btree_map::Entry, BTreeMap, BTreeSet},
    fmt,
};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_fleet_records::{fingerprint, DeviceKey, KeyBook};
use serde_json::{Map, Value};

use crate::Env;

/// The key book of Connected Devices: which keys to trust, and which fleet this computer
/// belongs to.
///
/// Take both from here for every step, with [`Self::env`]. A module that takes only the keys
/// doesn't notice that its computer has left the fleet, and the permissions of that fleet would
/// go on counting.
///
/// ```
/// use cortexkit_fleet_guard::CarrierBook;
///
/// let computer = "0000000000000000000000000000000a";
/// // The module stored this fleet before it was stopped.
/// let mut book = CarrierBook::new(Some("fleet-one".into()));
/// assert!(book.env(computer, 1).keys.is_none());
///
/// // The person has removed this computer from the account.
/// let taken = book.take(br#"{"fleet_id": null, "devices": [], "computers": []}"#)?;
/// assert!(taken.fleet_changed); // Store `book.fleet_id()` and call `recheck` now.
/// assert_eq!(book.env(computer, 1).fleet_id, None);
/// # Ok::<(), cortexkit_fleet_guard::BookError>(())
/// ```
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CarrierBook {
    fleet_id: Option<String>,
    /// The last known membership of that fleet. The guard's state remembers it over a restart.
    membership: Option<String>,
    hold: Option<String>,
    /// Once the carrier has told us the fleet, losing the watch does not pause permissions again.
    read_first_book: bool,
    /// The id of the last question for everything again. Gone when a new pause may be needed,
    /// because an answer to it could then lack a removal.
    question: Option<String>,
    /// `None` before the first message, after an unreadable one, and once the watch has ended.
    keys: Option<Keys>,
}

/// The lists of one message. They are sorted, so that the order of its rows makes no difference.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Keys {
    /// The computer that the book is for. `None` when the message doesn't say it.
    box_id: Option<String>,
    devices: BTreeMap<String, DeviceKey>,
    tap_devices: BTreeMap<String, DeviceKey>,
    computers: BTreeMap<String, BTreeSet<[u8; 32]>>,
}

impl CarrierBook {
    /// Starts without keys. `last_fleet` is the [`Self::fleet_id`] that the module stored, or
    /// `None` if it never stored one.
    #[must_use]
    pub fn new(last_fleet: Option<String>) -> Self {
        Self {
            fleet_id: last_fleet.filter(|id| !id.is_empty()),
            ..Self::default()
        }
    }

    /// Takes in one message of `callosum.fleet_keybook_watch`, or the reply of a read, as it
    /// came. It replaces the message before it.
    ///
    /// When something [changed](Taken::changed), call [`crate::Guard::recheck`] at once.
    ///
    /// After an error the keys are gone until the next message that can be read. The last known
    /// fleet and hold stay.
    pub fn take(&mut self, message: &[u8]) -> Result<Taken, BookError> {
        // Taken out first, so that no error leaves the old keys in place.
        let old_keys = self.keys.take();
        let book: Object =
            serde_json::from_slice(message).map_err(|_| BookError::BookUndecodable)?;

        // A missing member means that the carrier can't tell yet. Only `null` means no fleet.
        let fleet_id = match book.get("fleet_id") {
            None => self.fleet_id.clone(),
            Some(Value::Null) => None,
            Some(Value::String(id)) if !id.is_empty() => Some(id.clone()),
            Some(_) => return Err(BookError::MemberInvalid { member: "fleet_id" }),
        };
        let membership = match book.get("membership") {
            // An older carrier doesn't send it, and a computer without a fleet has none.
            None if fleet_id.is_some() && fleet_id == self.fleet_id => self.membership.clone(),
            None => None,
            Some(Value::String(id)) if !id.is_empty() => Some(id.clone()),
            Some(_) => {
                return Err(BookError::MemberInvalid {
                    member: "membership",
                })
            }
        };
        let names_fleet = book.contains_key("fleet_id");
        let hold = match book.get("hold") {
            None | Some(Value::Null) if !names_fleet => self.hold.clone(),
            None | Some(Value::Null) => None,
            Some(Value::String(id)) if (1..=64).contains(&id.len()) => Some(id.clone()),
            Some(_) => return Err(BookError::MemberInvalid { member: "hold" }),
        };
        let (keys, unread) = Keys::read(&book)?;

        let taken = Taken {
            fleet_changed: fleet_id != self.fleet_id,
            membership_changed: membership != self.membership,
            hold_changed: hold != self.hold,
            first_book: names_fleet && !self.read_first_book,
            keys_changed: old_keys.as_ref() != Some(&keys),
            unread,
        };
        // The first membership that is heard of ends nothing.
        if taken.fleet_changed
            || taken.hold_changed
            || (taken.membership_changed && self.membership.is_some())
        {
            self.question = None;
        }
        self.fleet_id = fleet_id;
        self.membership = membership;
        self.hold = hold;
        self.keys = Some(keys);
        self.read_first_book |= names_fleet;
        Ok(taken)
    }

    /// The watch has ended, so the keys are gone until the next message. A device could be
    /// removed meanwhile, and nobody would hear of it. The last known fleet stays.
    ///
    /// Returns whether the keys were there before, so that a module can say in its health when
    /// it lost them.
    pub fn lost(&mut self) -> bool {
        self.question = None;
        self.keys.take().is_some()
    }

    /// The `request` to send with `callosum.fleet_resync` when [`crate::Guard::paused`] says
    /// that a catch-up is needed, or to acknowledge a hold. `None` without a fleet, and with a
    /// hold also until a book of this run has named the fleet: Connected Devices takes an
    /// acknowledgment only for the fleet that it named.
    ///
    /// It's the same one when the module has to ask again, so a late answer to the first time
    /// still counts. It's another one after a change of fleet, known membership or hold, after
    /// [`Self::lost`] and after a start of the module.
    pub fn question(&mut self, random: &mut dyn FnMut(&mut [u8])) -> Option<&str> {
        if self.fleet_id.is_none() || (self.hold.is_some() && !self.read_first_book) {
            return None;
        }
        let id = self
            .question
            .get_or_insert_with(|| crate::prepare::random_id(random));
        Some(id)
    }

    /// Whether a `fleet.records_caught_up` with this `request` answers [`Self::question`]. Pass
    /// it on to [`crate::Guard::records_caught_up`] only then. A message never answers the
    /// question while a hold stands.
    ///
    /// A message without a `request` answers nobody's question, so the pause goes on with a
    /// carrier that doesn't provide `fleet-resync-request/v1`.
    #[must_use]
    pub fn answered(&self, request: Option<&str>) -> bool {
        self.hold.is_none() && self.question.is_some() && self.question.as_deref() == request
    }

    /// The last known fleet of this computer, or `None` when it belongs to none. Store it with
    /// the guard's state, and pass it to [`Self::new`] at the next start.
    #[must_use]
    pub fn fleet_id(&self) -> Option<&str> {
        self.fleet_id.as_deref()
    }

    /// The last known hold, if there is one. It stays after [`Self::lost`] and when a book
    /// says neither which fleet this computer belongs to nor which hold stands.
    #[must_use]
    pub fn hold(&self) -> Option<&str> {
        self.hold.as_deref()
    }

    /// Whether this run still needs a readable book that answers which fleet this computer
    /// belongs to, or that it belongs to none, before permissions can count.
    #[must_use]
    pub fn awaits_first_book(&self) -> bool {
        !self.read_first_book
    }

    /// The surroundings of the next step. `machine_id` is this computer: 32 lowercase hex
    /// characters.
    ///
    /// [`Env::keys`] is `None` while there are no keys, and also when the book is for another
    /// computer. [`Env::tap`] isn't in the book: set it from the computer's own setting.
    #[must_use]
    pub fn env<'a>(&'a self, machine_id: &'a str, now_ms: u64) -> Env<'a> {
        let usable = self.keys.as_ref().is_some_and(|keys| {
            keys.box_id
                .as_deref()
                .is_none_or(|box_id| box_id == machine_id)
        });
        let keys = usable.then_some(self as &dyn KeyBook);
        Env {
            membership: self.membership.as_deref(),
            hold: self.hold(),
            awaits_first_book: self.awaits_first_book(),
            ..Env::new(self.fleet_id(), machine_id, keys, now_ms)
        }
    }
}

/// Knows nobody while there are no keys. Pass it to a step through [`CarrierBook::env`], which
/// also tells the guard that the keys are missing, so that it waits for them.
impl KeyBook for CarrierBook {
    fn device(&self, fingerprint: &str) -> Option<DeviceKey> {
        self.keys.as_ref()?.devices.get(fingerprint).cloned()
    }

    fn tap_device(&self, fingerprint: &str) -> Option<DeviceKey> {
        self.keys.as_ref()?.tap_devices.get(fingerprint).cloned()
    }

    fn computer(&self, box_id: &str) -> Vec<[u8; 32]> {
        self.keys
            .as_ref()
            .and_then(|keys| keys.computers.get(box_id))
            .map(|keys| keys.iter().copied().collect())
            .unwrap_or_default()
    }
}

/// What [`CarrierBook::take`] found in a message.
#[derive(Clone, Debug, Eq, PartialEq)]
#[must_use = "a change needs a recheck, and unread rows belong in the module's health"]
#[non_exhaustive]
pub struct Taken {
    /// The computer belongs to another fleet than before, or to none. Store
    /// [`CarrierBook::fleet_id`] together with the guard's state.
    pub fleet_changed: bool,
    /// This computer has another membership of its fleet than before, so it was removed and came
    /// back, or the carrier has named the membership for the first time since the module's start.
    /// [`crate::Guard::recheck`] tells the two apart. There's nothing to store.
    pub membership_changed: bool,
    /// The hold came, ended or changed to another one. Recheck before acknowledging a hold.
    pub hold_changed: bool,
    /// The keys differ from those before the message, or there were none before it.
    pub keys_changed: bool,
    /// The rows that were left out, in the order of the message. Say in the module's health that
    /// these devices or computers can't be checked and that it needs a newer version.
    pub unread: Vec<Unread>,
    first_book: bool,
}

impl Taken {
    /// Whether the module has to call [`crate::Guard::recheck`] now.
    #[must_use]
    pub const fn changed(&self) -> bool {
        self.fleet_changed
            || self.membership_changed
            || self.hold_changed
            || self.keys_changed
            || self.first_book
    }
}

/// A row of the key book that this version can't read. What its device or computer signed
/// waits, and it can still count later.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct Unread {
    pub list: BookList,
    /// The `fingerprint` of a device or the `box_id` of a computer, as the row has it. `None`
    /// when the row doesn't name one.
    pub id: Option<String>,
    pub reason: UnreadReason,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.list.name())?;
        if let Some(id) = &self.id {
            write!(f, " {id:?}")?;
        }
        write!(f, ": {}", self.reason)
    }
}

/// The lists of the carrier's key book.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BookList {
    /// The first keys, which sign only after the person was checked.
    Devices,
    /// The second keys, which sign after a tap.
    TapDevices,
    Computers,
}

impl BookList {
    /// The member of the message that holds the list.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Devices => "devices",
            Self::TapDevices => "tap_devices",
            Self::Computers => "computers",
        }
    }

    const fn id_member(self) -> &'static str {
        match self {
            Self::Devices | Self::TapDevices => "fingerprint",
            Self::Computers => "box_id",
        }
    }
}

/// Why a row was left out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum UnreadReason {
    /// The row isn't a JSON object.
    RowInvalid,
    /// `member` is missing or has another type than this version knows.
    MemberInvalid { member: &'static str },
    /// This version can't check a signature with a key of this form.
    KeyUnknown,
    /// The `fingerprint` isn't the one of the key.
    FingerprintMismatch,
}

impl UnreadReason {
    /// The stable code, for logs and for a caller in another language.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::RowInvalid => "row_invalid",
            Self::MemberInvalid { .. } => "member_invalid",
            Self::KeyUnknown => "key_unknown",
            Self::FingerprintMismatch => "fingerprint_mismatch",
        }
    }
}

impl fmt::Display for UnreadReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        if let Self::MemberInvalid { member } = self {
            write!(f, " at {member}")?;
        }
        Ok(())
    }
}

/// A message that isn't a key book. The keys are gone until the next one that can be read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum BookError {
    /// It isn't one JSON object.
    BookUndecodable,
    /// `member` has a value that it can't have, or it's a list that has to be there and is
    /// missing.
    MemberInvalid { member: &'static str },
}

impl BookError {
    /// The stable code, for logs and for a caller in another language.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::BookUndecodable => "book_undecodable",
            Self::MemberInvalid { .. } => "member_invalid",
        }
    }
}

impl fmt::Display for BookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        if let Self::MemberInvalid { member } = self {
            write!(f, " at {member}")?;
        }
        Ok(())
    }
}

impl std::error::Error for BookError {}

type Object = Map<String, Value>;

impl Keys {
    fn read(book: &Object) -> Result<(Self, Vec<Unread>), BookError> {
        let box_id = match book.get("box_id") {
            None => None,
            Some(Value::String(id)) => Some(id.clone()),
            Some(_) => return Err(BookError::MemberInvalid { member: "box_id" }),
        };
        let mut rows = Rows::default();
        let mut keys = Self {
            box_id,
            devices: rows.read(book, BookList::Devices, read_device, join_devices)?,
            tap_devices: rows.read(book, BookList::TapDevices, read_device, join_devices)?,
            computers: rows.read(book, BookList::Computers, read_computer, |known, more| {
                known.extend(more);
            })?,
        };
        // An unread row can say that a device was removed, or that its key signs without a
        // check. So another row about the same key doesn't count either, in whichever list.
        for id in &rows.unknown {
            keys.devices.remove(id);
            keys.tap_devices.remove(id);
            keys.computers.remove(id);
        }
        Ok((keys, rows.unread))
    }
}

/// Collects over all lists what couldn't be read.
#[derive(Default)]
struct Rows {
    unread: Vec<Unread>,
    /// The ids that unread rows speak of.
    unknown: BTreeSet<String>,
}

impl Rows {
    /// Reads one list. `join` puts two rows with the same id together.
    fn read<T>(
        &mut self,
        book: &Object,
        list: BookList,
        read: fn(&Object) -> Result<(String, T), UnreadReason>,
        join: fn(&mut T, T),
    ) -> Result<BTreeMap<String, T>, BookError> {
        let rows = match book.get(list.name()) {
            Some(Value::Array(rows)) => rows.as_slice(),
            None if list == BookList::TapDevices => &[],
            _ => {
                return Err(BookError::MemberInvalid {
                    member: list.name(),
                })
            }
        };
        let mut known = BTreeMap::new();
        for row in rows {
            let Some(row) = row.as_object() else {
                self.unread.push(Unread {
                    list,
                    id: None,
                    reason: UnreadReason::RowInvalid,
                });
                continue;
            };
            match read(row) {
                Ok((id, value)) => match known.entry(id) {
                    Entry::Vacant(entry) => {
                        entry.insert(value);
                    }
                    Entry::Occupied(mut entry) => join(entry.get_mut(), value),
                },
                Err(reason) => {
                    let id = text(row, list.id_member()).ok().map(str::to_owned);
                    // The row can have a readable key and no fingerprint, or a wrong one.
                    let key = text(row, PUBLIC_KEY).ok().and_then(decode);
                    self.unknown.extend(id.clone());
                    self.unknown.extend(key.map(|key| fingerprint(&key)));
                    self.unread.push(Unread { list, id, reason });
                }
            }
        }
        Ok(known)
    }
}

const PUBLIC_KEY: &str = "public_key_b64url";
const PUBLIC_KEYS: &str = "public_keys_b64url";

fn read_device(row: &Object) -> Result<(String, DeviceKey), UnreadReason> {
    let id = text(row, "fingerprint")?;
    let public_key = decode(text(row, PUBLIC_KEY)?)
        .filter(|key| is_device_key(key))
        .ok_or(UnreadReason::KeyUnknown)?;
    if fingerprint(&public_key) != id {
        return Err(UnreadReason::FingerprintMismatch);
    }
    let key = DeviceKey {
        public_key,
        registered_at_ms: time(row, "registered_at_ms")?,
        removed_after: row
            .contains_key("removed_after")
            .then(|| time(row, "removed_after"))
            .transpose()?,
    };
    Ok((id.to_owned(), key))
}

/// Both rows have the same key, because its fingerprint is their id. A removal in either of them
/// has to hold. With the earliest registration, neither row can undo the removal of the other.
fn join_devices(known: &mut DeviceKey, more: DeviceKey) {
    known.registered_at_ms = known.registered_at_ms.min(more.registered_at_ms);
    known.removed_after = known.removed_after.max(more.removed_after);
}

fn read_computer(row: &Object) -> Result<(String, BTreeSet<[u8; 32]>), UnreadReason> {
    let id = text(row, "box_id")?;
    let invalid = UnreadReason::MemberInvalid {
        member: PUBLIC_KEYS,
    };
    let keys = row
        .get(PUBLIC_KEYS)
        .and_then(Value::as_array)
        .ok_or(invalid)?
        .iter()
        .map(|key| {
            decode(key.as_str().ok_or(invalid)?)
                .and_then(|key| key.try_into().ok())
                .ok_or(UnreadReason::KeyUnknown)
        })
        .collect::<Result<_, _>>()?;
    Ok((id.to_owned(), keys))
}

fn text<'a>(row: &'a Object, member: &'static str) -> Result<&'a str, UnreadReason> {
    row.get(member)
        .and_then(Value::as_str)
        .ok_or(UnreadReason::MemberInvalid { member })
}

fn time(row: &Object, member: &'static str) -> Result<u64, UnreadReason> {
    row.get(member)
        .and_then(Value::as_u64)
        .ok_or(UnreadReason::MemberInvalid { member })
}

fn decode(text: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).ok()
}

/// Whether the key has one of the two forms that `cortexkit-fleet-records` checks signatures
/// with: an uncompressed P-256 point, or a 2048-bit RSA key with the exponent 65537. With any
/// other key it calls a good signature invalid, and the guard would refuse the record for good
/// instead of keeping it until a later version can check it.
fn is_device_key(key: &[u8]) -> bool {
    /// The encoded form (DER) of an RSA public key up to its modulus, whose first bit has to
    /// be set.
    const RSA_START: &[u8] = &[
        0x30, 0x82, 0x01, 0x22, 0x30, 0x0d, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01,
        0x01, 0x01, 0x05, 0x00, 0x03, 0x82, 0x01, 0x0f, 0x00, 0x30, 0x82, 0x01, 0x0a, 0x02, 0x82,
        0x01, 0x01, 0x00,
    ];
    const RSA_EXPONENT: &[u8] = &[0x02, 0x03, 0x01, 0x00, 0x01];
    match key.len() {
        65 => key[0] == 4,
        294 => {
            key.starts_with(RSA_START)
                && key[RSA_START.len()] >= 0x80
                && key.ends_with(RSA_EXPONENT)
        }
        _ => false,
    }
}
