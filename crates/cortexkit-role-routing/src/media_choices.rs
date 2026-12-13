//! Media engines available to a consumer (`route.media_choices`).
//!
//! Call only routers declaring `media_choices`. The router admits the consumer
//! and lists usable engines; it does not rank them or choose one for the caller.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::errors::Refusal;
use crate::members::Members;

/// Consumer and catalog media kind to list. Unknown request members fail.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct MediaChoicesRequest {
    pub consumer: String,
    pub kind: String,
}

impl MediaChoicesRequest {
    pub fn new(consumer: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            consumer: consumer.into(),
            kind: kind.into(),
        }
    }
}

/// How a media engine is billed. Other wire values make the answer malformed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum MediaBilling {
    PerUse,
    Subscription,
    Free,
}

/// One available engine and its catalog facts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MediaEngineChoice {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub local: bool,
    pub billing: MediaBilling,
    /// Catalog `rate.*` keys and their values, copied without interpretation.
    pub prices: Map<String, Value>,
    /// Catalog `limit.*` and `capability.*` keys and their values.
    pub facts: Map<String, Value>,
}

impl MediaEngineChoice {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        local: bool,
        billing: MediaBilling,
    ) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            name: None,
            local,
            billing,
            prices: Map::new(),
            facts: Map::new(),
        }
    }

    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

/// Sorted, unranked engines from the stated catalog version; empty is valid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MediaChoicesAnswer {
    pub catalog_version: String,
    pub consumer: String,
    pub kind: String,
    pub engines: Vec<MediaEngineChoice>,
}

impl MediaChoicesAnswer {
    pub fn new(
        catalog_version: impl Into<String>,
        consumer: impl Into<String>,
        kind: impl Into<String>,
    ) -> Self {
        Self {
            catalog_version: catalog_version.into(),
            consumer: consumer.into(),
            kind: kind.into(),
            engines: Vec::new(),
        }
    }
}

/// Decode a strict request after discovery has declared `media_choices`.
/// Consumer admission and kind recognition require router state.
pub fn parse_media_choices_request(params: &Value) -> Result<MediaChoicesRequest, Refusal> {
    let members = Members::of(params)?;
    for field in members.object.keys() {
        if field != "consumer" && field != "kind" {
            return Err(members.refuse(field, "unknown request member"));
        }
    }
    Ok(MediaChoicesRequest::new(
        members.text("consumer", None)?,
        members.text("kind", None)?,
    ))
}

/// A violation visible from the request and decoded answer alone.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MediaChoicesProblem {
    Consumer,
    Kind,
    EnginesOrder,
}

impl std::fmt::Display for MediaChoicesProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Consumer => f.write_str("consumer does not echo the request"),
            Self::Kind => f.write_str("kind does not echo the request"),
            Self::EnginesOrder => {
                f.write_str("engines must be bytewise sorted and unique by provider/model")
            }
        }
    }
}

/// Check the consumer and kind echoes and strict bytewise engine order.
/// Billing's closed set is enforced on decode.
pub fn check_media_choices(
    request: &MediaChoicesRequest,
    answer: &MediaChoicesAnswer,
) -> Result<(), MediaChoicesProblem> {
    if answer.consumer != request.consumer {
        return Err(MediaChoicesProblem::Consumer);
    }
    if answer.kind != request.kind {
        return Err(MediaChoicesProblem::Kind);
    }
    if !answer
        .engines
        .windows(2)
        .all(|pair| (&pair[0].provider, &pair[0].model) < (&pair[1].provider, &pair[1].model))
    {
        return Err(MediaChoicesProblem::EnginesOrder);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::errors::RefusalCode;
    use serde_json::json;

    #[test]
    fn media_choices_checks_echo_bytewise_order_and_unique_pairs() {
        let request = MediaChoicesRequest::new("consumer", "image");
        let mut answer = MediaChoicesAnswer::new("catalog-1", "consumer", "image");
        assert_eq!(check_media_choices(&request, &answer), Ok(()));
        answer.engines = vec![
            MediaEngineChoice::new("Z", "a", false, MediaBilling::PerUse).with_name("Image"),
            MediaEngineChoice::new("Z", "é", false, MediaBilling::Subscription),
            MediaEngineChoice::new("a", "a", true, MediaBilling::Free),
        ];
        assert_eq!(check_media_choices(&request, &answer), Ok(()));
        answer.consumer = "other".into();
        assert_eq!(
            check_media_choices(&request, &answer),
            Err(MediaChoicesProblem::Consumer)
        );
        answer.consumer = request.consumer.clone();
        answer.kind = "video".into();
        assert_eq!(
            check_media_choices(&request, &answer),
            Err(MediaChoicesProblem::Kind)
        );
        answer.kind = request.kind.clone();
        for (i, j) in [(0, 1), (1, 2)] {
            answer.engines.swap(i, j);
            assert_eq!(
                check_media_choices(&request, &answer),
                Err(MediaChoicesProblem::EnginesOrder)
            );
            answer.engines.swap(i, j);
        }
        answer.engines[1].model = "a".into();
        assert_eq!(
            check_media_choices(&request, &answer),
            Err(MediaChoicesProblem::EnginesOrder)
        );
    }

    #[test]
    fn media_choices_request_refuses_bad_members_but_kind_is_open() {
        for field in ["consumer", "kind"] {
            let mut body = json!({"consumer":"consumer", "kind":"image"});
            body.as_object_mut().unwrap().remove(field);
            let refusal = parse_media_choices_request(&body).unwrap_err();
            assert_eq!(refusal.code, RefusalCode::InvalidRequest);
            assert_eq!(refusal.detail["field"], field);
            for value in [Value::Null, json!(""), json!(1)] {
                body[field] = value;
                let refusal = parse_media_choices_request(&body).unwrap_err();
                assert_eq!(refusal.code, RefusalCode::InvalidRequest);
                assert_eq!(refusal.detail["field"], field);
            }
        }
        let body = json!({"consumer":"opaque / 名\n".repeat(200), "kind":"future-kind"});
        assert_eq!(
            serde_json::to_value(parse_media_choices_request(&body).unwrap()).unwrap(),
            body
        );
    }

    #[test]
    fn media_choices_wire_keeps_catalog_objects_and_tolerates_unknown_answer_members() {
        let engine = json!({
            "provider":"p", "model":"m", "local":false, "billing":"subscription",
            "prices":{"rate.output_image.per_image.resolution.1k":0.04},
            "facts":{"capability.aspect_ratios":["1:1","16:9"], "capability.options":{"future":null}}
        });
        let expected =
            json!({"catalog_version":"v1", "consumer":"c", "kind":"image", "engines":[engine]});
        let mut future = expected.clone();
        future["extra"] = json!(true);
        future["engines"][0]["extra"] = json!(true);
        let answer: MediaChoicesAnswer = serde_json::from_value(future).unwrap();
        assert_eq!(answer.engines[0].billing, MediaBilling::Subscription);
        assert_eq!(serde_json::to_value(answer).unwrap(), expected);

        for field in ["prices", "facts"] {
            let mut invalid = expected.clone();
            invalid["engines"][0][field] = json!([]);
            assert!(serde_json::from_value::<MediaChoicesAnswer>(invalid).is_err());
        }
    }
}
