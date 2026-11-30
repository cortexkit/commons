//! `agent_data.release`: on the source, once the move record reads
//! `activated` or the agent's location is recorded as an archive file.
//! The write freeze that `prepare` set becomes a durable
//! tombstone naming the new holder or archive, and the old copy is hidden. The reply
//! says whether later local writes are blocked ([`ReleaseReply::enforced`]):
//! when they are, the participant refuses its own local callers' writes to
//! these refs. The participant's own refusal can name the new holder by
//! `holderBox` when supplied, never by the `holder` pseudonym, or it can
//! name the archive id. When writes are not blocked, anything written
//! afterwards becomes a fork that `diverged` reports on a move back or a
//! restore. The refs must be the set `prepare`
//! named for this `cutId`, in any order; another set is refused
//! `invalid_state` ([`crate::step::check_ref_set`]).
//! Step: `exported` → `released`.
//!
//! The contract terms used here (source, receiver, cut, the door, driver
//! and the rest) are defined in the "Terms" section of `CONTRACT.md`.

use serde::{
    de::Error as _, ser::SerializeStruct, Deserialize, Deserializer, Serialize, Serializer,
};

use crate::errors::RefusalCode;
use crate::refs::{is_lower_hex, CutId, Refs};

/// Identifies the file in which an agent was archived (CONTRACT.md §7.10).
/// An archive id is exactly 32 lowercase hex characters. It is not a
/// [`CutId`]; participants must not assume the two ids have the same value.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct ArchiveId(String);

impl ArchiveId {
    /// Validates an archive id, returning `invalid_request` on failure.
    pub fn new(archive: impl Into<String>) -> Result<Self, RefusalCode> {
        let archive = archive.into();
        if is_lower_hex(&archive, 32) {
            Ok(Self(archive))
        } else {
            Err(RefusalCode::InvalidRequest)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ArchiveId {
    type Error = &'static str;

    fn try_from(archive: String) -> Result<Self, Self::Error> {
        Self::new(archive).map_err(|_| "archive must be exactly 32 lowercase hex characters")
    }
}

impl From<ArchiveId> for String {
    fn from(archive: ArchiveId) -> Self {
        archive.0
    }
}

/// Where the source sends the agent's data before leaving a tombstone
/// (CONTRACT.md §7.10).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReleaseTarget {
    /// The agent now lives on another Mac.
    Holder {
        /// The new holder's author pseudonym.
        holder: String,
        /// The new holder's permanent box id. Omit when unknown.
        holder_box: Option<String>,
    },
    /// The agent is saved to a file and held by no Mac.
    Archive { archive: ArchiveId },
}

/// The `release` request: `{refs, cutId, holder, holderBox?}` or
/// `{refs, cutId, archive}` (CONTRACT.md §7.10). Unknown members and
/// malformed values are refused `invalid_request`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "RawReleaseRequest")]
#[non_exhaustive]
pub struct ReleaseRequest {
    pub refs: Refs,
    pub cut_id: CutId,
    pub target: ReleaseTarget,
}

impl ReleaseRequest {
    pub fn new(refs: Refs, cut_id: CutId, holder: impl Into<String>) -> Self {
        Self {
            refs,
            cut_id,
            target: ReleaseTarget::Holder {
                holder: holder.into(),
                holder_box: None,
            },
        }
    }

    /// Release the refs on the source to an archive file instead of a Mac.
    pub fn to_archive(refs: Refs, cut_id: CutId, archive: ArchiveId) -> Self {
        Self {
            refs,
            cut_id,
            target: ReleaseTarget::Archive { archive },
        }
    }

    /// Set the holder's box id: exactly 32 lowercase hex characters.
    /// An archive has no holder, so it cannot have a box id.
    pub fn with_holder_box(mut self, holder_box: impl Into<String>) -> Result<Self, &'static str> {
        let ReleaseTarget::Holder {
            holder_box: target_box,
            ..
        } = &mut self.target
        else {
            return Err("holderBox is not allowed with archive");
        };
        *target_box = Some(check_holder_box(holder_box.into())?);
        Ok(self)
    }
}

impl Serialize for ReleaseRequest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let has_box = matches!(
            self.target,
            ReleaseTarget::Holder {
                holder_box: Some(_),
                ..
            }
        );
        let mut wire = serializer.serialize_struct("ReleaseRequest", 3 + usize::from(has_box))?;
        wire.serialize_field("refs", &self.refs)?;
        wire.serialize_field("cutId", &self.cut_id)?;
        match &self.target {
            ReleaseTarget::Holder { holder, holder_box } => {
                wire.serialize_field("holder", holder)?;
                if let Some(holder_box) = holder_box {
                    wire.serialize_field("holderBox", holder_box)?;
                }
            }
            ReleaseTarget::Archive { archive } => wire.serialize_field("archive", archive)?,
        }
        wire.end()
    }
}

// Keep the target members on a strict wire struct: flattening the target
// would prevent Serde from enforcing deny_unknown_fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename = "ReleaseRequest")]
struct RawReleaseRequest {
    refs: Refs,
    #[serde(rename = "cutId")]
    cut_id: CutId,
    #[serde(default, deserialize_with = "deserialize_holder")]
    holder: Option<String>,
    #[serde(
        rename = "holderBox",
        default,
        deserialize_with = "deserialize_holder_box"
    )]
    holder_box: Option<String>,
    #[serde(default, deserialize_with = "deserialize_archive")]
    archive: Option<String>,
}

impl TryFrom<RawReleaseRequest> for ReleaseRequest {
    type Error = &'static str;

    fn try_from(raw: RawReleaseRequest) -> Result<Self, Self::Error> {
        let target = match (raw.holder, raw.archive) {
            (Some(holder), None) => ReleaseTarget::Holder {
                holder,
                holder_box: raw.holder_box.map(check_holder_box).transpose()?,
            },
            (None, Some(archive)) => {
                if raw.holder_box.is_some() {
                    return Err("holderBox is not allowed with archive");
                }
                ReleaseTarget::Archive {
                    archive: archive.try_into()?,
                }
            }
            (Some(_), Some(_)) => return Err("holder and archive are mutually exclusive"),
            (None, None) => return Err("release requires holder or archive"),
        };
        Ok(Self {
            refs: raw.refs,
            cut_id: raw.cut_id,
            target,
        })
    }
}

fn check_holder_box(holder_box: String) -> Result<String, &'static str> {
    if is_lower_hex(&holder_box, 32) {
        Ok(holder_box)
    } else {
        Err("holderBox must be exactly 32 lowercase hex characters")
    }
}

fn deserialize_holder<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    deserialize_present_string(de, "holder")
}

fn deserialize_holder_box<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    deserialize_present_string(de, "holderBox")
}

fn deserialize_archive<'de, D: Deserializer<'de>>(de: D) -> Result<Option<String>, D::Error> {
    deserialize_present_string(de, "archive")
}

// A supplied member must be a string; only an omitted member defaults to None.
fn deserialize_present_string<'de, D: Deserializer<'de>>(
    de: D,
    member: &str,
) -> Result<Option<String>, D::Error> {
    String::deserialize(de)
        .map(Some)
        .map_err(|error| D::Error::custom(format_args!("{member}: {error}")))
}

/// The `release` reply: `{enforced}`. Strict, and `enforced` is required:
/// a reply without it does not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct ReleaseReply {
    /// `true`: later local writes for these refs are refused, naming the
    /// holder by box id when supplied, or naming the archive. `false`: the
    /// tombstone is recorded and the old copy hidden, but writes are not
    /// blocked, so anything written afterwards becomes a fork that `diverged`
    /// reports on a move back or a restore.
    pub enforced: bool,
}

impl ReleaseReply {
    pub fn new(enforced: bool) -> Self {
        Self { enforced }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        idempotency::{compare, Repeat},
        request::Request,
        Op,
    };
    use serde_json::json;

    const BOX: &str = "0123456789abcdef0123456789abcdef";
    const CUT: &str = "7f3a9c2e5b8d41f6a0c3e9b7d2f84a15";
    const ARCHIVE: &str = "fedcba9876543210fedcba9876543210";

    fn archive_release(archive: &str) -> ReleaseRequest {
        ReleaseRequest::to_archive(
            Refs::new(vec![]).unwrap(),
            CutId::new(CUT).unwrap(),
            ArchiveId::new(archive).unwrap(),
        )
    }

    #[test]
    fn release_holder_retains_original_bytes() {
        let holder = ReleaseRequest::new(Refs::new(vec![]).unwrap(), CutId::new(CUT).unwrap(), "p");
        let with_box = holder.clone().with_holder_box(BOX).unwrap();
        for (request, wire) in [
            (
                holder,
                format!(r#"{{"refs":[],"cutId":"{CUT}","holder":"p"}}"#),
            ),
            (
                with_box,
                format!(r#"{{"refs":[],"cutId":"{CUT}","holder":"p","holderBox":"{BOX}"}}"#),
            ),
        ] {
            assert_eq!(serde_json::to_string(&request).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<ReleaseRequest>(&wire).unwrap(),
                request
            );
        }
    }

    #[test]
    fn release_holder_box_participates_in_repeats() {
        let request =
            ReleaseRequest::new(Refs::new(vec![]).unwrap(), CutId::new(CUT).unwrap(), "p");
        let without_box = Request::Release(request.clone());
        let with_box = Request::Release(request.clone().with_holder_box(BOX).unwrap());
        let another_box = Request::Release(
            request
                .with_holder_box("fedcba9876543210fedcba9876543210")
                .unwrap(),
        );

        let decoded = Request::decode(Op::Release.method(), &with_box.params()).unwrap();
        assert_eq!(compare(&with_box, &decoded), Repeat::Replay);
        for (first, repeat) in [
            (&with_box, &another_box),
            (&with_box, &without_box),
            (&without_box, &with_box),
        ] {
            assert_eq!(
                compare(first, repeat).refusal(),
                Some(RefusalCode::IdReused)
            );
        }
    }

    #[test]
    fn release_archive_target_participates_in_repeats() {
        let holder = Request::Release(ReleaseRequest::new(
            Refs::new(vec![]).unwrap(),
            CutId::new(CUT).unwrap(),
            "p",
        ));
        let archive = Request::Release(archive_release(ARCHIVE));
        let another_archive = Request::Release(archive_release("1234567890abcdef1234567890abcdef"));

        let decoded = Request::decode(Op::Release.method(), &archive.params()).unwrap();
        assert_eq!(compare(&archive, &decoded), Repeat::Replay);
        for (first, repeat) in [
            (&holder, &archive),
            (&archive, &holder),
            (&archive, &another_archive),
        ] {
            assert_eq!(
                compare(first, repeat).refusal(),
                Some(RefusalCode::IdReused)
            );
        }
    }

    #[test]
    fn release_archive_round_trips_with_an_id_distinct_from_its_cut() {
        let archive = ArchiveId::new(ARCHIVE).unwrap();
        assert_eq!(archive.as_str(), ARCHIVE);
        assert_eq!(serde_json::to_value(&archive).unwrap(), json!(ARCHIVE));
        assert_eq!(
            serde_json::from_value::<ArchiveId>(json!(ARCHIVE)).unwrap(),
            archive
        );

        let request = archive_release(ARCHIVE);
        let wire = json!({"refs": [], "cutId": CUT, "archive": ARCHIVE});
        assert_eq!(serde_json::to_value(&request).unwrap(), wire);
        let decoded = Request::decode(Op::Release.method(), &wire).unwrap();
        assert_eq!(decoded, Request::Release(request.clone()));
        assert_eq!(
            request.with_holder_box(BOX),
            Err("holderBox is not allowed with archive")
        );
    }

    #[test]
    fn release_refuses_invalid_target_combinations() {
        for (members, names) in [
            (
                json!({"holder": "p", "archive": ARCHIVE}),
                &["holder", "archive"][..],
            ),
            (json!({}), &["holder", "archive"]),
            (
                json!({"archive": ARCHIVE, "holderBox": BOX}),
                &["holderBox"],
            ),
            (json!({"archive": ARCHIVE, "future": true}), &["future"]),
            (json!({"holder": null, "archive": ARCHIVE}), &["holder"]),
        ] {
            let mut params = json!({"refs": [], "cutId": CUT});
            params
                .as_object_mut()
                .unwrap()
                .extend(members.as_object().unwrap().clone());
            let error = Request::decode(Op::Release.method(), &params).unwrap_err();
            assert_eq!(error.code, RefusalCode::InvalidRequest, "{params}");
            for name in names {
                assert!(error.message.contains(name), "{params}: {error:?}");
            }
        }
    }

    #[test]
    fn release_refuses_malformed_archive_and_names_the_member() {
        for malformed in [
            json!("FEDCBA9876543210FEDCBA9876543210"),
            json!(&ARCHIVE[..31]),
            json!(format!("{ARCHIVE}0")),
            json!("fedcba9876543210fedcba987654321g"),
            json!(null),
            json!(42),
        ] {
            let params = json!({"refs": [], "cutId": CUT, "archive": malformed});
            let error = Request::decode(Op::Release.method(), &params).unwrap_err();
            assert_eq!(error.code, RefusalCode::InvalidRequest, "{malformed}");
            assert!(error.message.contains("archive"), "{malformed}: {error:?}");
            assert!(serde_json::from_value::<ArchiveId>(malformed.clone()).is_err());
            if let Some(value) = malformed.as_str() {
                assert_eq!(ArchiveId::new(value), Err(RefusalCode::InvalidRequest));
            }
        }
    }

    #[test]
    fn release_refuses_malformed_holder_box_and_names_the_member() {
        for malformed in [
            json!("0123456789ABCDEF0123456789ABCDEF"),
            json!(&BOX[..31]),
            json!(format!("{BOX}0")),
            json!("0123456789abcdef0123456789abcdeg"),
            json!(null),
            json!(42),
        ] {
            let params = json!({"refs": [], "cutId": CUT, "holder": "p", "holderBox": malformed});
            let error = Request::decode(Op::Release.method(), &params).unwrap_err();
            assert_eq!(error.code, RefusalCode::InvalidRequest, "{malformed}");
            assert!(
                error.message.contains("holderBox"),
                "{malformed}: {error:?}"
            );
        }
    }

    #[test]
    fn release_reply_requires_enforced() {
        for enforced in [true, false] {
            let wire = serde_json::json!({ "enforced": enforced });
            let reply: ReleaseReply = serde_json::from_value(wire.clone()).unwrap();
            assert_eq!(reply, ReleaseReply::new(enforced));
            assert_eq!(serde_json::to_value(reply).unwrap(), wire);
        }
        assert!(serde_json::from_value::<ReleaseReply>(serde_json::json!({})).is_err());
        assert!(
            serde_json::from_value::<ReleaseReply>(serde_json::json!({"enforced": "yes"})).is_err()
        );
    }
}
