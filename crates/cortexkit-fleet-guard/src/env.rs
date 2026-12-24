use cortexkit_fleet_records::KeyBook;

/// Everything that the guard needs to know about this moment. It reads no clock and asks
/// nobody, so the same state and the same `Env` always give the same step.
#[derive(Clone, Copy)]
#[non_exhaustive]
pub struct Env<'a> {
    /// The fleet that this computer belongs to. `None` says that it belongs to none, and then
    /// nothing from records is in effect. It doesn't mean "can't tell just now": while the
    /// carrier can't be asked, pass the last known fleet.
    pub fleet_id: Option<&'a str>,
    /// This computer: 32 lowercase hex characters.
    pub machine_id: &'a str,
    /// The trusted keys, or `None` while they can't be read. What was proven before stays in
    /// effect then. An empty key book is something else: it says that no signer is known.
    pub keys: Option<&'a dyn KeyBook>,
    /// Milliseconds since the Unix epoch.
    pub now_ms: u64,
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
            machine_id,
            keys,
            now_ms,
        }
    }

    /// The current fleet. An empty id means none, so that it can't match a record's own.
    pub(crate) fn fleet(&self) -> Option<&'a str> {
        self.fleet_id.filter(|id| !id.is_empty())
    }
}
