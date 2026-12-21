//! Strict request levels. Records carry strings so newer levels still decode.

use serde::{Deserialize, Serialize};

/// Abstract request levels. `Ord` is only for deterministic collection sorting;
/// it does not rank capabilities or define fallback order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ServiceTier {
    #[default]
    Standard,
    Fast,
    Ultrafast,
    Priority,
    Flex,
    Spot,
}

impl ServiceTier {
    /// Every recognised request level, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::Standard,
        Self::Fast,
        Self::Ultrafast,
        Self::Priority,
        Self::Flex,
        Self::Spot,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Fast => "fast",
            Self::Ultrafast => "ultrafast",
            Self::Priority => "priority",
            Self::Flex => "flex",
            Self::Spot => "spot",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "standard" => Some(Self::Standard),
            "fast" => Some(Self::Fast),
            "ultrafast" => Some(Self::Ultrafast),
            "priority" => Some(Self::Priority),
            "flex" => Some(Self::Flex),
            "spot" => Some(Self::Spot),
            _ => None,
        }
    }

    pub fn is_standard(&self) -> bool {
        *self == Self::Standard
    }

    /// Whether this level requires an exact match rather than speed fallback.
    pub const fn is_exact_only(self) -> bool {
        matches!(self, Self::Priority | Self::Flex | Self::Spot)
    }
}

/// Read a raw request member before generic decoding, so an unknown level
/// receives `unsupported_tier` naming `service_tier`, not a decode error.
pub fn parse_request(
    value: Option<&serde_json::Value>,
) -> Result<Option<ServiceTier>, &'static str> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .and_then(ServiceTier::parse)
            .map(Some)
            .ok_or("unsupported_tier"),
    }
}

pub(crate) fn parse_member(
    value: Option<&serde_json::Value>,
) -> Result<Option<ServiceTier>, crate::errors::Refusal> {
    parse_request(value).map_err(|reason| {
        let mut refusal = crate::errors::Refusal::invalid_request("service_tier", reason);
        refusal.detail.insert("reason".into(), reason.into());
        refusal
    })
}

/// Eligible levels in attempt order. Only the speed levels fall back.
pub fn fallback(requested: ServiceTier) -> impl Iterator<Item = ServiceTier> {
    use ServiceTier::{Fast, Flex, Priority, Spot, Standard, Ultrafast};

    let levels: &[ServiceTier] = match requested {
        Standard => &[Standard],
        Fast => &[Fast, Standard],
        Ultrafast => &[Ultrafast, Fast, Standard],
        Priority => &[Priority],
        Flex => &[Flex],
        Spot => &[Spot],
    };
    levels.iter().copied()
}

/// Producer-side tier check used by `select::check_answer` and available to
/// account-answer producers. An explicit request requires a chosen tier from
/// its [`fallback`] sequence, including for standard or exact-only requests.
/// With no explicit request, a settings-led decision may omit the chosen tier
/// or choose any recognised level; this check does not choose for the router.
/// A decision-bound `route.account_for` answer must instead return exactly the
/// decision's chosen non-standard tier: pass that tier as the effective
/// request here and also require equality.
pub fn check_chosen(requested: Option<ServiceTier>, chosen: Option<&str>) -> bool {
    match chosen {
        None => requested.is_none(),
        Some(chosen) => ServiceTier::parse(chosen).is_some_and(|chosen| {
            requested.is_none_or(|requested| fallback(requested).any(|level| level == chosen))
        }),
    }
}

pub(crate) fn deserialize_request<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<ServiceTier>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    parse_request(value.as_ref())
        .map_err(|reason| serde::de::Error::custom(format!("service_tier: {reason}")))
}

/// Producer check only. Record readers retain unknown applied levels.
pub fn check_applied(value: Option<&str>) -> Result<(), &'static str> {
    match value {
        None | Some("fast" | "ultrafast" | "priority" | "flex" | "spot") => Ok(()),
        Some(_) => Err("unsupported_tier"),
    }
}
