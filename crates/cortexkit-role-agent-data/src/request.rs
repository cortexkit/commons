//! The request shape seven ops share, and [`Request`], one value for any of
//! the ten ops, decoded from a method name and its params.

use std::collections::HashSet;

use serde::{de::Error as _, Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{
    busy::BusyRequest,
    describe::DescribeRequest,
    deserialize_object,
    errors::{decode_request, ErrorBody, RefusalCode},
    refs::{is_digest, CutId, Ref, Refs},
    release::ReleaseRequest,
    Op,
};

/// `{refs, cutId}`: the request of `status`, `prepare`, `export`,
/// `diverged`, `import`, `activate` and `abort`. [`Request::decode`]
/// checks which ops allow `sourceCutId`, `carried`, `others` or `receiver_reads`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[non_exhaustive]
pub struct CutRequest {
    pub refs: Refs,
    #[serde(rename = "cutId")]
    pub cut_id: CutId,
    /// The cut the archive was sealed under, not this restore's `cutId`.
    /// Only `import`, `activate` and `abort` during a restore from an
    /// archive file carry this member. [`Request::decode`] refuses it on
    /// every other op.
    #[serde(rename = "sourceCutId", skip_serializing_if = "Option::is_none")]
    pub source_cut_id: Option<CutId>,
    /// Exact streams carried for a participant that did not export them on
    /// this move. Only `diverged`, `import` and `activate` accept this member.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub carried: Option<Carried>,
    /// Every ref of the same cut that isn't in `refs`, whichever participant
    /// holds it. Only `prepare` accepts this member, and only a participant
    /// that lists [`crate::describe::PREPARE_OTHERS`] gets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others: Option<Refs>,
    /// The formats that the same module on the receiver says it can read. Only
    /// `prepare` accepts this member, and only a participant that lists
    /// [`crate::describe::PREPARE_RECEIVER_READS`] gets it. `None` is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver_reads: Option<Vec<String>>,
}

impl CutRequest {
    pub fn new(refs: Refs, cut_id: CutId) -> Self {
        Self {
            refs,
            cut_id,
            source_cut_id: None,
            carried: None,
            others: None,
            receiver_reads: None,
        }
    }

    /// Name the cut an archive was sealed under on a restore step.
    pub fn with_source_cut_id(mut self, source_cut_id: CutId) -> Self {
        self.source_cut_id = Some(source_cut_id);
        self
    }

    pub fn with_carried(mut self, carried: Carried) -> Self {
        self.carried = Some(carried);
        self
    }

    /// Name the rest of the cut on `prepare`. A ref can't be in both lists.
    pub fn with_others(mut self, others: Refs) -> Result<Self, &'static str> {
        if others
            .iter()
            .any(|other| self.refs.iter().any(|own| own == other))
        {
            return Err("others names a ref that refs holds");
        }
        self.others = Some(others);
        Ok(self)
    }

    /// Pass on what the receiver's module has declared as `formats.reads`.
    pub fn with_receiver_reads(mut self, reads: Vec<String>) -> Self {
        self.receiver_reads = Some(reads);
        self
    }

    /// Whether the receiver has declared that it can read `format`. Unknown is no.
    pub fn receiver_can_read(&self, format: &str) -> bool {
        self.receiver_reads
            .iter()
            .flatten()
            .any(|read| read == format)
    }

    /// Whether the cut holds `wanted`, in this request or in the rest that
    /// `others` names. Without `others` the rest is unknown and counts as missing.
    pub fn cut_holds(&self, wanted: &Ref) -> bool {
        self.refs
            .iter()
            .chain(self.others.iter().flat_map(|others| others.iter()))
            .any(|held| held == wanted)
    }
}

impl<'de> Deserialize<'de> for CutRequest {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            refs: Refs,
            #[serde(rename = "cutId")]
            cut_id: CutId,
            #[serde(
                rename = "sourceCutId",
                default,
                deserialize_with = "deserialize_source_cut_id"
            )]
            source_cut_id: Option<CutId>,
            #[serde(default, deserialize_with = "deserialize_carried")]
            carried: Option<Carried>,
            #[serde(default, deserialize_with = "deserialize_others")]
            others: Option<Refs>,
            #[serde(default, deserialize_with = "deserialize_receiver_reads")]
            receiver_reads: Option<Vec<String>>,
        }

        let wire: Wire = deserialize_object(de)?;
        if wire.carried.is_some() && wire.source_cut_id.is_some() {
            return Err(D::Error::custom(
                "carried and sourceCutId cannot be combined",
            ));
        }
        let request = Self {
            refs: wire.refs,
            cut_id: wire.cut_id,
            source_cut_id: wire.source_cut_id,
            carried: wire.carried,
            others: None,
            receiver_reads: wire.receiver_reads,
        };
        match wire.others {
            Some(others) => request.with_others(others).map_err(D::Error::custom),
            None => Ok(request),
        }
    }
}

fn deserialize_source_cut_id<'de, D: Deserializer<'de>>(de: D) -> Result<Option<CutId>, D::Error> {
    CutId::deserialize(de)
        .map(Some)
        .map_err(|error| D::Error::custom(format_args!("sourceCutId: {error}")))
}

fn deserialize_carried<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Carried>, D::Error> {
    Carried::deserialize(de).map(Some)
}

fn deserialize_receiver_reads<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<Vec<String>>, D::Error> {
    let reads = Vec::<String>::deserialize(de)
        .map_err(|error| D::Error::custom(format_args!("receiver_reads: {error}")))?;
    let unique = reads
        .iter()
        .enumerate()
        .all(|(index, read)| !read.is_empty() && !reads[..index].contains(read));
    if !unique {
        return Err(D::Error::custom(
            "receiver_reads needs different, non-empty formats",
        ));
    }
    Ok(Some(reads))
}

fn deserialize_others<'de, D: Deserializer<'de>>(de: D) -> Result<Option<Refs>, D::Error> {
    Refs::deserialize(de)
        .map(Some)
        .map_err(|error| D::Error::custom(format_args!("others: {error}")))
}

/// Why the driver is sending carried streams (CONTRACT.md §7.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum CarriedKind {
    /// The module was installed after the agent arrived.
    Late,
    /// The agent moved on before the module was installed.
    Move,
}

/// The streams a participant must check and read under their original names.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[non_exhaustive]
pub struct Carried {
    pub kind: CarriedKind,
    pub agent_id: String,
    pub streams: Vec<CarriedStream>,
}

impl Carried {
    pub fn new(
        kind: CarriedKind,
        agent_id: impl Into<String>,
        streams: Vec<CarriedStream>,
    ) -> Result<Self, &'static str> {
        let mut names = HashSet::with_capacity(streams.len());
        for stream in &streams {
            stream.validate()?;
            if !names.insert(&stream.session_ref) {
                return Err("carried streams must have unique sessionRef values");
            }
        }
        Ok(Self {
            kind,
            agent_id: agent_id.into(),
            streams,
        })
    }
}

impl<'de> Deserialize<'de> for Carried {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            kind: CarriedKind,
            agent_id: String,
            streams: Vec<CarriedStream>,
        }

        let wire: Wire = deserialize_object(de)?;
        Self::new(wire.kind, wire.agent_id, wire.streams).map_err(D::Error::custom)
    }
}

/// One carried stream, with its trim floor, end and SHA-256 over `[0, end)`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[non_exhaustive]
pub struct CarriedStream {
    #[serde(rename = "sessionRef")]
    pub session_ref: String,
    pub floor: u64,
    pub end: u64,
    pub digest: String,
}

impl CarriedStream {
    pub fn new(
        session_ref: impl Into<String>,
        floor: u64,
        end: u64,
        digest: impl Into<String>,
    ) -> Result<Self, &'static str> {
        let stream = Self {
            session_ref: session_ref.into(),
            floor,
            end,
            digest: digest.into(),
        };
        stream.validate()?;
        Ok(stream)
    }

    fn validate(&self) -> Result<(), &'static str> {
        const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

        if self.floor > self.end {
            return Err("carried stream floor must be at most end");
        }
        if self.end > MAX_SAFE_INTEGER {
            return Err("carried stream floor and end must be JSON safe integers");
        }
        if !is_digest(&self.digest) {
            return Err("carried stream digest must be 64 lowercase hex characters");
        }
        Ok(())
    }
}

impl<'de> Deserialize<'de> for CarriedStream {
    fn deserialize<D: Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            #[serde(rename = "sessionRef")]
            session_ref: String,
            floor: u64,
            end: u64,
            digest: String,
        }

        let wire: Wire = deserialize_object(de)?;
        Self::new(wire.session_ref, wire.floor, wire.end, wire.digest).map_err(D::Error::custom)
    }
}

/// Any of the ten requests, tagged by its op.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    Describe(DescribeRequest),
    Busy(BusyRequest),
    Status(CutRequest),
    Prepare(CutRequest),
    Export(CutRequest),
    Diverged(CutRequest),
    Import(CutRequest),
    Activate(CutRequest),
    Abort(CutRequest),
    Release(ReleaseRequest),
}

impl Request {
    /// Decodes `params` as the request of the op named `method`. An unknown
    /// method or params that do not decode are refused `invalid_request`.
    pub fn decode(method: &str, params: &Value) -> Result<Self, ErrorBody> {
        let op = Op::from_method(method).ok_or_else(|| {
            ErrorBody::new(
                RefusalCode::InvalidRequest,
                format!("{method:?} is not an agent-data/v1 op"),
            )
        })?;
        if !matches!(op, Op::Import | Op::Activate | Op::Abort)
            && params.get("sourceCutId").is_some()
        {
            return Err(ErrorBody::new(
                RefusalCode::InvalidRequest,
                format!("sourceCutId is not allowed on {method}"),
            ));
        }
        if !matches!(op, Op::Diverged | Op::Import | Op::Activate)
            && params.get("carried").is_some()
        {
            return Err(ErrorBody::new(
                RefusalCode::InvalidRequest,
                format!("carried is not allowed on {method}"),
            ));
        }
        if op != Op::Prepare && params.get("others").is_some() {
            return Err(ErrorBody::new(
                RefusalCode::InvalidRequest,
                format!("others is not allowed on {method}"),
            ));
        }
        if op != Op::Prepare && params.get("receiver_reads").is_some() {
            return Err(ErrorBody::new(
                RefusalCode::InvalidRequest,
                format!("receiver_reads is not allowed on {method}"),
            ));
        }
        Ok(match op {
            Op::Describe => Self::Describe(decode_request(params)?),
            Op::Busy => Self::Busy(decode_request(params)?),
            Op::Status => Self::Status(decode_request(params)?),
            Op::Prepare => Self::Prepare(decode_request(params)?),
            Op::Export => Self::Export(decode_request(params)?),
            Op::Diverged => Self::Diverged(decode_request(params)?),
            Op::Import => Self::Import(decode_request(params)?),
            Op::Activate => Self::Activate(decode_request(params)?),
            Op::Abort => Self::Abort(decode_request(params)?),
            Op::Release => Self::Release(decode_request(params)?),
        })
    }

    pub fn op(&self) -> Op {
        match self {
            Self::Describe(_) => Op::Describe,
            Self::Busy(_) => Op::Busy,
            Self::Status(_) => Op::Status,
            Self::Prepare(_) => Op::Prepare,
            Self::Export(_) => Op::Export,
            Self::Diverged(_) => Op::Diverged,
            Self::Import(_) => Op::Import,
            Self::Activate(_) => Op::Activate,
            Self::Abort(_) => Op::Abort,
            Self::Release(_) => Op::Release,
        }
    }

    /// The request's params as JSON, the inverse of [`Request::decode`].
    pub fn params(&self) -> Value {
        let value = match self {
            Self::Describe(r) => serde_json::to_value(r),
            Self::Busy(r) => serde_json::to_value(r),
            Self::Status(r)
            | Self::Prepare(r)
            | Self::Export(r)
            | Self::Diverged(r)
            | Self::Import(r)
            | Self::Activate(r)
            | Self::Abort(r) => serde_json::to_value(r),
            Self::Release(r) => serde_json::to_value(r),
        };
        value.expect("a request always serializes")
    }

    /// The request's `cutId`; `describe` and `busy` carry none.
    pub fn cut_id(&self) -> Option<&CutId> {
        match self {
            Self::Describe(_) | Self::Busy(_) => None,
            Self::Status(r)
            | Self::Prepare(r)
            | Self::Export(r)
            | Self::Diverged(r)
            | Self::Import(r)
            | Self::Activate(r)
            | Self::Abort(r) => Some(&r.cut_id),
            Self::Release(r) => Some(&r.cut_id),
        }
    }

    /// The same request with its refs sorted, so two requests that differ
    /// only in ref order compare equal. Used by idempotency, which compares
    /// refs as a set.
    pub fn with_sorted_refs(&self) -> Request {
        let mut request = self.clone();
        match &mut request {
            Self::Describe(_) => {}
            Self::Busy(r) => r.refs = r.refs.sorted(),
            Self::Status(r)
            | Self::Prepare(r)
            | Self::Export(r)
            | Self::Diverged(r)
            | Self::Import(r)
            | Self::Activate(r)
            | Self::Abort(r) => {
                r.refs = r.refs.sorted();
                r.others = r.others.as_ref().map(Refs::sorted);
                // The receiver may have been updated since the first request.
                r.receiver_reads = None;
            }
            Self::Release(r) => r.refs = r.refs.sorted(),
        }
        request
    }

    /// The request's refs; `describe` carries none.
    pub fn refs(&self) -> Option<&Refs> {
        match self {
            Self::Describe(_) => None,
            Self::Busy(r) => Some(&r.refs),
            Self::Status(r)
            | Self::Prepare(r)
            | Self::Export(r)
            | Self::Diverged(r)
            | Self::Import(r)
            | Self::Activate(r)
            | Self::Abort(r) => Some(&r.refs),
            Self::Release(r) => Some(&r.refs),
        }
    }
}
