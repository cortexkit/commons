use std::fmt;

/// What a caller can expect when it repeats the refused call with the same bytes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Class {
    /// The same bytes are refused again. Acknowledge the delivery; repeating it is useless.
    Final,
    /// The cause lies outside the bytes. A record can be delivered again, or an inventory
    /// read restarted from the first page.
    Retry,
}

/// A call that changed nothing: no new state, no answer to report.
///
/// `CONTRACT.md` lists every code with its cause.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Refusal {
    RecordUndecodable,
    KindInvalid,
    IssuerInvalid,
    WrongComputer,
    NoCurrentFleet,
    FleetMismatch,
    GrantFleetScope,
    SignerKindInvalid,
    PayloadMismatch,
    /// A proven record, or a removal or a deny made here, has this id already.
    RecordConflict,
    /// Another record under this id still waits for its check, and this one can't be checked
    /// either. Whichever of them is genuine counts once the keys are there.
    RecordUnsettled,
    SignatureInvalid,
    StateFull,
    CursorInvalid,
    /// The recovery inventory changed. Start again without the last snapshot or cursor.
    SnapshotChanged,
    /// `field` is the path that the payload's own rules refuse, for example `rows[0].actions`.
    GrantInvalid {
        field: String,
    },
    VocabularyUnknown,
    RemovalInvalid,
    /// `field` is the path that the payload's own rules refuse, for example `rows[0].actions`.
    DenyInvalid {
        field: String,
    },
}

impl Refusal {
    /// The stable code, for logs and for a caller in another language.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::RecordUndecodable => "record_undecodable",
            Self::KindInvalid => "kind_invalid",
            Self::IssuerInvalid => "issuer_invalid",
            Self::WrongComputer => "wrong_computer",
            Self::NoCurrentFleet => "no_current_fleet",
            Self::FleetMismatch => "fleet_mismatch",
            Self::GrantFleetScope => "grant_fleet_scope",
            Self::SignerKindInvalid => "signer_kind_invalid",
            Self::PayloadMismatch => "payload_mismatch",
            Self::RecordConflict => "record_conflict",
            Self::RecordUnsettled => "record_unsettled",
            Self::SignatureInvalid => "signature_invalid",
            Self::StateFull => "state_full",
            Self::CursorInvalid => "cursor_invalid",
            Self::SnapshotChanged => "snapshot_changed",
            Self::GrantInvalid { .. } => "grant_invalid",
            Self::VocabularyUnknown => "vocabulary_unknown",
            Self::RemovalInvalid => "removal_invalid",
            Self::DenyInvalid { .. } => "deny_invalid",
        }
    }

    pub const fn class(&self) -> Class {
        match self {
            Self::NoCurrentFleet
            | Self::FleetMismatch
            | Self::RecordUnsettled
            | Self::StateFull
            | Self::SnapshotChanged => Class::Retry,
            _ => Class::Final,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())?;
        if let Self::GrantInvalid { field } | Self::DenyInvalid { field } = self {
            write!(f, " at {field}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Refusal {}
