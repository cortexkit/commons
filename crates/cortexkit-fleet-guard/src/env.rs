use cortexkit_fleet_records::KeyBook;

/// What this computer's own setting asks for before a permission counts that a person gave with
/// a tap, so without a check of who it was.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub enum Tap {
    /// A tap is enough for an everyday permission. Every other one still needs the check.
    Allowed,
    /// The person has to be checked for every permission.
    NeedsCheck,
    /// The setting can't be read now. Such a permission waits, and nobody is asked to confirm it.
    #[default]
    Unknown,
}

/// Everything that the guard needs to know about this moment. It reads no clock and asks
/// nobody, so the same state and the same `Env` always give the same step.
///
/// [`crate::CarrierBook::env`] makes one with the keys and the fleet of the same message.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Env<'a> {
    /// The fleet that this computer belongs to. `None` says that it belongs to none, and then
    /// nothing from records is in effect. It doesn't mean "can't tell just now": while the
    /// carrier can't be asked, pass the last known fleet.
    pub fleet_id: Option<&'a str>,
    /// An opaque id of this computer's present membership of the fleet, from the member
    /// `membership` of the key book. `None` means "not known", and then nothing is compared.
    ///
    /// The same fleet with another membership says that this computer was removed and came back.
    /// A module that was stopped meanwhile can't see that in any other way.
    pub membership: Option<&'a str>,
    /// The last known hold. Permissions stay paused while it stands and until a new catch-up.
    pub hold: Option<&'a str>,
    /// Whether this run is still waiting for its first readable book. This pauses permissions
    /// without clearing the saved catch-up.
    pub awaits_first_book: bool,
    /// This computer: 32 lowercase hex characters.
    pub machine_id: &'a str,
    /// The trusted keys, or `None` while they can't be read. What was proven before stays in
    /// effect then. An empty key book is something else: it says that no signer is known.
    pub keys: Option<&'a dyn KeyBook>,
    /// Milliseconds since the Unix epoch.
    pub now_ms: u64,
    /// Whether a tap is enough here. [`Self::new`] starts with [`Tap::Unknown`], so set it from
    /// the computer's setting, read anew for each step, and call [`crate::Guard::recheck`] when
    /// the setting changes. A stricter one takes nothing away that counts already.
    pub tap: Tap,
}

impl<'a> Env<'a> {
    pub fn new(
        fleet_id: Option<&'a str>,
        machine_id: &'a str,
        keys: Option<&'a dyn KeyBook>,
        now_ms: u64,
    ) -> Self {
        Self {
            fleet_id,
            membership: None,
            hold: None,
            awaits_first_book: false,
            machine_id,
            keys,
            now_ms,
            tap: Tap::Unknown,
        }
    }

    /// The current fleet. An empty id means none, so that it can't match a record's own.
    pub(crate) fn fleet(&self) -> Option<&'a str> {
        self.fleet_id.filter(|id| !id.is_empty())
    }

    pub(crate) fn membership(&self) -> Option<&'a str> {
        self.membership.filter(|id| !id.is_empty())
    }
}
