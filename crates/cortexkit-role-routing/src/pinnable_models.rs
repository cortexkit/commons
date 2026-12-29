//! Model pins a caller can use now (`route.pinnable_models`).
//!
//! Call only routers declaring `pinnable_models`. An answer describes one
//! router state, not a reservation or a guarantee about a later `route.select`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub use crate::billing::Billing;
use crate::errors::{Refusal, RefusalCode};
use crate::members::Members;

const DEFAULT_LIMIT: usize = 25;

/// A page of model pins for a consumer. The routing scope supplies the project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(deny_unknown_fields)]
pub struct PinnableModelsRequest {
    pub consumer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

impl PinnableModelsRequest {
    pub fn new(consumer: impl Into<String>) -> Self {
        Self {
            consumer: consumer.into(),
            query: None,
            limit: None,
            cursor: None,
        }
    }

    pub fn with_query(mut self, query: impl Into<String>) -> Self {
        self.query = Some(query.into());
        self
    }

    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn with_cursor(mut self, cursor: impl Into<String>) -> Self {
        self.cursor = Some(cursor.into());
        self
    }
}

/// The select refusal for a blocked pin, without its human-readable message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PinnableCause {
    pub code: RefusalCode,
    pub detail: Map<String, Value>,
}

impl PinnableCause {
    pub fn new(code: RefusalCode, detail: Map<String, Value>) -> Self {
        Self { code, detail }
    }
}

/// One provider/model pair and what selecting it with a pin can do now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PinnableModel {
    pub provider: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub pinnable: bool,
    pub variants: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
    pub service_tiers: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing: Option<Billing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<PinnableCause>,
}

impl PinnableModel {
    pub fn new(provider: impl Into<String>, model: impl Into<String>, pinnable: bool) -> Self {
        Self {
            provider: provider.into(),
            model: model.into(),
            display_name: None,
            pinnable,
            variants: Vec::new(),
            default_variant: None,
            service_tiers: Vec::new(),
            billing: None,
            cause: None,
        }
    }

    pub fn with_display_name(mut self, name: impl Into<String>) -> Self {
        self.display_name = Some(name.into());
        self
    }

    pub fn with_billing(mut self, billing: Billing) -> Self {
        self.billing = Some(billing);
        self
    }

    pub fn with_cause(mut self, cause: PinnableCause) -> Self {
        self.cause = Some(cause);
        self
    }
}

/// The router's page at the stated catalog version, with usable pins first.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PinnableModelsAnswer {
    pub catalog_version: String,
    pub consumer: String,
    pub models: Vec<PinnableModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

impl PinnableModelsAnswer {
    pub fn new(catalog_version: impl Into<String>, consumer: impl Into<String>) -> Self {
        Self {
            catalog_version: catalog_version.into(),
            consumer: consumer.into(),
            models: Vec::new(),
            next_cursor: None,
        }
    }

    pub fn with_next_cursor(mut self, cursor: impl Into<String>) -> Self {
        self.next_cursor = Some(cursor.into());
        self
    }
}

/// Decode a strict request. Consumer admission and cursor binding require router state.
pub fn parse_pinnable_models_request(params: &Value) -> Result<PinnableModelsRequest, Refusal> {
    let members = Members::of(params)?;
    for field in members.object.keys() {
        if !matches!(field.as_str(), "consumer" | "query" | "limit" | "cursor") {
            return Err(members.refuse(field, "unknown request member"));
        }
    }
    let mut request = PinnableModelsRequest::new(members.text("consumer", None)?);
    request.query = members.optional::<String>("query")?;
    if let Some(query) = &request.query {
        if query.len() > 256 {
            return Err(members.refuse("query", "query must be at most 256 UTF-8 bytes"));
        }
        if !query.chars().all(char::is_whitespace) && query_words(query).is_empty() {
            return Err(members.refuse("query", "query must contain a word or only whitespace"));
        }
    }
    request.limit = members.optional("limit")?;
    if request
        .limit
        .is_some_and(|limit| !(1..=100).contains(&limit))
    {
        return Err(members.refuse("limit", "limit must be a whole number from 1 to 100"));
    }
    request.cursor = members.optional_text("cursor", None)?;
    Ok(request)
}

fn is_separator(c: char) -> bool {
    matches!(c, '/' | '-' | '_' | '.' | ':')
}

/// Split a query into lowercase words. Request validation distinguishes a blank
/// query from a query of separators with no words.
pub fn query_words(query: &str) -> Vec<String> {
    query
        .split(|c: char| c.is_whitespace() || is_separator(c))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Does every word from [`query_words`] occur in the pair name or display name?
/// Each word can match a different name. The names' separators are ignored.
pub fn matches(words: &[String], provider: &str, model: &str, display_name: Option<&str>) -> bool {
    fn normalized(name: &str) -> String {
        name.replace(is_separator, "").to_lowercase()
    }
    let pair = normalized(&format!("{provider}/{model}"));
    let display = display_name.map(normalized);
    words
        .iter()
        .all(|word| pair.contains(word) || display.as_ref().is_some_and(|name| name.contains(word)))
}

/// A violation visible from one request and its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PinnableModelsProblem {
    Consumer,
    Limit,
    ModelsOrder,
    DuplicateModel { index: usize },
    VariantsOrder { index: usize },
    ServiceTiersOrder { index: usize },
    DefaultVariant { index: usize },
    Cause { index: usize },
    BlockedWithoutQuery { index: usize },
}

impl std::fmt::Display for PinnableModelsProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Consumer => f.write_str("consumer does not echo the request"),
            Self::Limit => f.write_str("models exceeds the requested page size"),
            Self::ModelsOrder => f.write_str("pinnable models must come before blocked models"),
            Self::DuplicateModel { index } => {
                write!(f, "models[{index}] repeats a provider/model pair")
            }
            Self::VariantsOrder { index } => {
                write!(
                    f,
                    "models[{index}].variants must be bytewise sorted and unique"
                )
            }
            Self::ServiceTiersOrder { index } => write!(
                f,
                "models[{index}].service_tiers must be bytewise sorted and unique"
            ),
            Self::DefaultVariant { index } => {
                write!(f, "models[{index}].default_variant is not in variants")
            }
            Self::Cause { index } => {
                write!(
                    f,
                    "models[{index}].cause must appear only for a blocked model"
                )
            }
            Self::BlockedWithoutQuery { index } => {
                write!(f, "models[{index}] is blocked, but the query has no words")
            }
        }
    }
}

/// Check the reply's echo, page size and per-page invariants. Ranking within
/// each half and consistency across pages are not checked here.
pub fn check_pinnable_models(
    request: &PinnableModelsRequest,
    answer: &PinnableModelsAnswer,
) -> Result<(), PinnableModelsProblem> {
    if answer.consumer != request.consumer {
        return Err(PinnableModelsProblem::Consumer);
    }
    if answer.models.len() > request.limit.unwrap_or(DEFAULT_LIMIT) {
        return Err(PinnableModelsProblem::Limit);
    }
    let has_words = request
        .query
        .as_ref()
        .is_some_and(|query| !query_words(query).is_empty());
    let mut seen_blocked = false;
    let mut seen_pairs = HashSet::new();
    for (index, model) in answer.models.iter().enumerate() {
        if seen_blocked && model.pinnable {
            return Err(PinnableModelsProblem::ModelsOrder);
        }
        seen_blocked |= !model.pinnable;
        if !seen_pairs.insert((&model.provider, &model.model)) {
            return Err(PinnableModelsProblem::DuplicateModel { index });
        }
        if !model.variants.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(PinnableModelsProblem::VariantsOrder { index });
        }
        if !model.service_tiers.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err(PinnableModelsProblem::ServiceTiersOrder { index });
        }
        if model
            .default_variant
            .as_ref()
            .is_some_and(|default| !model.variants.contains(default))
        {
            return Err(PinnableModelsProblem::DefaultVariant { index });
        }
        if model.cause.is_some() == model.pinnable {
            return Err(PinnableModelsProblem::Cause { index });
        }
        if !has_words && !model.pinnable {
            return Err(PinnableModelsProblem::BlockedWithoutQuery { index });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> (PinnableModelsRequest, PinnableModelsAnswer) {
        let request = PinnableModelsRequest::new("example").with_query("birch");
        let mut answer = PinnableModelsAnswer::new("catalog-1", "example");
        let mut row = PinnableModel::new("z", "birch", true).with_billing(Billing::PerToken);
        row.variants = vec!["low".into(), "é".into()];
        row.default_variant = Some("low".into());
        row.service_tiers = vec!["standard".into(), "é".into()];
        answer.models = vec![
            row,
            PinnableModel::new("a", "birch", true),
            PinnableModel::new("z", "ash", false).with_cause(PinnableCause::new(
                RefusalCode::parse("future_refusal"),
                Map::from_iter([("causes".into(), json!([{"test": {"nested": true}}]))]),
            )),
        ];
        (request, answer)
    }

    fn invalid(params: Value, field: &str) {
        let refusal = parse_pinnable_models_request(&params).unwrap_err();
        assert_eq!(refusal.code, RefusalCode::InvalidRequest);
        assert_eq!(refusal.detail["field"], field);
    }

    #[test]
    fn pinnable_models_requires_an_object_and_nonempty_consumer() {
        invalid(json!([]), "params");
        for value in [json!({}), json!({"consumer": ""}), json!({"consumer": 1})] {
            invalid(value, "consumer");
        }
        let params = json!({"consumer": "long / opaque 名".repeat(200)});
        let request = parse_pinnable_models_request(&params).unwrap();
        assert_eq!(serde_json::to_value(request).unwrap(), params);
    }

    #[test]
    fn pinnable_models_refuses_extra_members_even_when_null() {
        invalid(json!({"consumer": "example", "project": null}), "project");
    }

    #[test]
    fn pinnable_models_query_checks_bytes_and_words() {
        for wrong in [
            json!(false),
            json!("é".repeat(129)),
            json!(" /-_.:\u{2003}"),
        ] {
            invalid(json!({"consumer": "example", "query": wrong}), "query");
        }
        for query in ["é".repeat(128), "\u{2003}\t".into(), String::new()] {
            let request = PinnableModelsRequest::new("example").with_query(query);
            assert_eq!(
                parse_pinnable_models_request(&json!(request)).unwrap(),
                request
            );
        }
    }

    #[test]
    fn pinnable_models_limit_checks_whole_number_and_range() {
        for wrong in [json!(0), json!(101), json!(-1), json!(1.5), json!("25")] {
            invalid(json!({"consumer": "example", "limit": wrong}), "limit");
        }
        for limit in [1, 100] {
            let request = PinnableModelsRequest::new("example").with_limit(limit);
            assert_eq!(
                parse_pinnable_models_request(&json!(request)).unwrap(),
                request
            );
        }
    }

    #[test]
    fn pinnable_models_cursor_is_opaque_nonempty_text() {
        for wrong in [json!(""), json!([])] {
            invalid(json!({"consumer": "example", "cursor": wrong}), "cursor");
        }
        let request = PinnableModelsRequest::new("example").with_cursor(" \n?🔑 ");
        assert_eq!(
            parse_pinnable_models_request(&json!(request)).unwrap(),
            request
        );
    }

    #[test]
    fn pinnable_models_optional_nulls_are_absent() {
        let params = json!({"consumer": "example", "query": null, "limit": null, "cursor": null});
        assert_eq!(
            parse_pinnable_models_request(&params).unwrap(),
            PinnableModelsRequest::new("example")
        );
    }

    #[test]
    fn pinnable_models_query_words_split_the_named_separators_and_whitespace() {
        assert_eq!(
            query_words("  ÖAK//map-le_bir.ch:ÉLM\u{2003}ASH\n"),
            ["öak", "map", "le", "bir", "ch", "élm", "ash"]
        );
    }

    #[test]
    fn pinnable_models_match_every_word_across_names_and_removed_separators() {
        let words = query_words("ÖAKbirch ÉLMASH");
        assert!(matches(&words, "Ö-AK", "bir_ch", Some("ÉLM.ASH")));
        assert!(!matches(&words, "Ö-AK", "bir_ch", None));
        assert!(!matches(
            &query_words("öakbirch outside"),
            "Ö-AK",
            "bir_ch",
            None
        ));
    }

    #[test]
    fn pinnable_models_checks_consumer_echo() {
        let (request, mut answer) = fixture();
        answer.consumer = "other".into();
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::Consumer)
        );
    }

    #[test]
    fn pinnable_models_checks_explicit_and_default_row_limits() {
        let mut answer = PinnableModelsAnswer::new("catalog-1", "example");
        let request = PinnableModelsRequest::new("example");
        for index in 0..25 {
            answer
                .models
                .push(PinnableModel::new("a", index.to_string(), true));
        }
        assert_eq!(check_pinnable_models(&request, &answer), Ok(()));
        assert_eq!(
            check_pinnable_models(&request.clone().with_limit(24), &answer),
            Err(PinnableModelsProblem::Limit)
        );
        answer.models.push(PinnableModel::new("a", "25", true));
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::Limit)
        );
    }

    #[test]
    fn pinnable_models_checks_halves_but_not_router_ranking() {
        let (request, mut answer) = fixture();
        assert_eq!(check_pinnable_models(&request, &answer), Ok(()));
        answer.models.swap(1, 2);
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::ModelsOrder)
        );
    }

    #[test]
    fn pinnable_models_rejects_nonadjacent_pairs_even_across_halves() {
        let (request, mut answer) = fixture();
        answer.models[2].model = answer.models[0].model.clone();
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::DuplicateModel { index: 2 })
        );
    }

    #[test]
    fn pinnable_models_variants_must_be_sorted_and_unique() {
        let (request, mut answer) = fixture();
        for variants in [vec!["é", "low"], vec!["low", "low"]] {
            answer.models[0].variants = variants.into_iter().map(str::to_owned).collect();
            assert_eq!(
                check_pinnable_models(&request, &answer),
                Err(PinnableModelsProblem::VariantsOrder { index: 0 })
            );
        }
    }

    #[test]
    fn pinnable_models_tiers_must_be_sorted_and_unique() {
        let (request, mut answer) = fixture();
        for tiers in [vec!["é", "standard"], vec!["standard", "standard"]] {
            answer.models[0].service_tiers = tiers.into_iter().map(str::to_owned).collect();
            assert_eq!(
                check_pinnable_models(&request, &answer),
                Err(PinnableModelsProblem::ServiceTiersOrder { index: 0 })
            );
        }
    }

    #[test]
    fn pinnable_models_default_must_be_listed() {
        let (request, mut answer) = fixture();
        answer.models[0].default_variant = Some("unlisted".into());
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::DefaultVariant { index: 0 })
        );
    }

    #[test]
    fn pinnable_models_cause_is_required_for_blocked_rows_only() {
        let (request, mut answer) = fixture();
        let cause = answer.models[2].cause.take();
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::Cause { index: 2 })
        );
        answer.models[0].cause = cause;
        assert_eq!(
            check_pinnable_models(&request, &answer),
            Err(PinnableModelsProblem::Cause { index: 0 })
        );
    }

    #[test]
    fn pinnable_models_no_query_or_whitespace_never_lists_blocked_models() {
        let (mut request, answer) = fixture();
        for query in [None, Some("\u{2003}\n".into())] {
            request.query = query;
            assert_eq!(
                check_pinnable_models(&request, &answer),
                Err(PinnableModelsProblem::BlockedWithoutQuery { index: 2 })
            );
        }
        let empty = PinnableModelsAnswer::new("catalog-1", "example");
        assert_eq!(check_pinnable_models(&request, &empty), Ok(()));
    }

    #[test]
    fn pinnable_models_wire_keeps_cause_detail_and_ignores_new_members() {
        let (_, answer) = fixture();
        let wire = json!(answer);
        assert_eq!(
            wire["models"][2]["cause"],
            json!({
                "code": "future_refusal", "detail": {"causes": [{"test": {"nested": true}}]}
            })
        );
        let mut future = wire.clone();
        future["extra"] = json!(1);
        future["models"][0]["extra"] = json!(2);
        future["models"][2]["cause"]["extra"] = json!(3);
        assert_eq!(
            serde_json::from_value::<PinnableModelsAnswer>(future).unwrap(),
            answer
        );
        let mut bad_detail = wire;
        bad_detail["models"][2]["cause"]["detail"] = json!([]);
        assert!(serde_json::from_value::<PinnableModelsAnswer>(bad_detail).is_err());
    }

    #[test]
    fn pinnable_models_wire_billing_is_closed() {
        let (_, answer) = fixture();
        let mut wire = json!(answer);
        assert_eq!(wire["models"][0]["billing"], "per_token");
        assert!(wire["models"][1].get("billing").is_none());
        wire["models"][0]["billing"] = json!("future");
        assert!(serde_json::from_value::<PinnableModelsAnswer>(wire).is_err());
    }
}
