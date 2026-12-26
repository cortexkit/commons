//! `classify.run` requests and their validators.
//!
//! A runner validates a request completely before it records anything or
//! calls a provider: [`parse_request`] decodes the request text naming the
//! first malformed field, [`check_request_bytes`] checks its size,
//! [`check_catalog_row`] the model's catalog row, and [`check_request`]
//! every limit the model's `role.describe` entry states. Each refusal
//! carries its code and `detail.field`.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use cortexkit_model_batch::{
    admission::{
        check_batch_id, check_catalog_row as check_row, check_max_cost_usd, check_request_size,
    },
    image::{
        check_images, check_resolved_images, check_unresolved_images, resolve_images, ImageLimits,
    },
};

pub use cortexkit_model_batch::admission::{
    effective_ceiling, is_batch_id, CatalogRow, BATCH_ID_MAX_LEN,
};

use crate::{
    describe::{Limits, ModelEntry, RoleDescribe},
    errors::Refusal,
    question::{
        bounded, check_question, unknown_type, DecodedImage, Image, ImageReference, Question,
        QuestionType, ResolveFailure,
    },
};

/// The catalog's word for a model that answers this role's questions: the
/// model catalog marks question-answering decision models `decision`.
pub const DECISION_KIND: &str = "decision";

/// The role's own name, which the first releases of this contract required as
/// the catalog `kind`. Still accepted, so rows that already state it keep
/// serving.
pub const CLASSIFIER_KIND: &str = "classifier";

/// Every catalog `kind` that can serve `classify.run`. Any other stated kind,
/// such as `extraction` (a different role) or `chat`, is
/// `model_not_classifier`.
pub const SERVING_KINDS: &[&str] = &[DECISION_KIND, CLASSIFIER_KIND];

/// The `classify.run` request.
///
/// Non-exhaustive so later optional members are additive: use
/// [`ClassifyRequest::new`] and the `with_*` setters, or decode one.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct ClassifyRequest {
    /// The idempotency key: 1 to [`BATCH_ID_MAX_LEN`] printable ASCII
    /// characters.
    pub batch_id: String,
    /// An optional catalog id, `<provider>/<model>`. A pin is never substituted.
    /// Omit only for a provider declaring `routed_models`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The questions, by caller-chosen id, in the order the caller wrote
    /// them.
    pub questions: IndexMap<String, Question>,
    /// The items, answered in this order.
    pub items: Vec<Item>,
    /// The batch's spend ceiling. Not part of the body identity; a lower
    /// value on a re-send becomes the batch's recorded ceiling (see
    /// [`effective_ceiling`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cost_usd: Option<Number>,
}

impl ClassifyRequest {
    pub fn new(
        batch_id: impl Into<String>,
        model: impl Into<String>,
        questions: IndexMap<String, Question>,
        items: Vec<Item>,
    ) -> Self {
        Self {
            batch_id: batch_id.into(),
            model: Some(model.into()),
            questions,
            items,
            max_cost_usd: None,
        }
    }

    /// Let a provider declaring `routed_models` select the model and account.
    pub fn routed(
        batch_id: impl Into<String>,
        questions: IndexMap<String, Question>,
        items: Vec<Item>,
    ) -> Self {
        Self {
            batch_id: batch_id.into(),
            model: None,
            questions,
            items,
            max_cost_usd: None,
        }
    }

    pub fn with_max_cost_usd(mut self, max_cost_usd: Number) -> Self {
        self.max_cost_usd = Some(max_cost_usd);
        self
    }
}

/// One item: `{state, images?}`.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct Item {
    /// A string, an object or an array, forwarded to the provider verbatim.
    /// Null, numbers and booleans are refused.
    pub state: Value,
    /// Only where the model's catalog row allows images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<Image>>,
}

impl Item {
    pub fn new(state: impl Into<Value>) -> Self {
        Self {
            state: state.into(),
            images: None,
        }
    }

    pub fn with_images(mut self, images: Vec<Image>) -> Self {
        self.images = Some(images);
        self
    }
}

/// Whether `state` is a kind the role forwards: a string, an object or an
/// array.
pub fn is_state(state: &Value) -> bool {
    matches!(state, Value::String(_) | Value::Object(_) | Value::Array(_))
}

/// Decode a `classify.run` request from its JSON text, refusing a malformed
/// one `invalid_params` naming the first malformed field. Decoding from the
/// text keeps the order of the questions and of each choice's options.
///
/// The refusal names `params` only when no narrower path applies: the text
/// is not JSON, or not an object. A problem deep inside an otherwise
/// well-formed request names its own path (`items[2].images[0]`, say),
/// never `params`.
pub fn parse_request(text: &str) -> Result<ClassifyRequest, Refusal> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| Refusal::invalid_params("params", format!("not JSON: {e}")))?;
    let Value::Object(params) = &value else {
        return Err(Refusal::invalid_params("params", "params is an object"));
    };
    let malformed = |field: String, what: &str| Refusal::invalid_params(field, what.to_owned());
    for (field, what) in [
        ("batch_id", "a string"),
        ("questions", "an object"),
        ("items", "an array"),
    ] {
        let ok = matches!(
            (params.get(field), what),
            (Some(Value::String(_)), "a string")
                | (Some(Value::Object(_)), "an object")
                | (Some(Value::Array(_)), "an array")
        );
        if !ok {
            return Err(malformed(field.to_owned(), &format!("{field} is {what}")));
        }
    }
    match params.get("model") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => return Err(malformed("model".into(), "model is a string")),
    }
    match params.get("max_cost_usd") {
        None | Some(Value::Null) | Some(Value::Number(_)) => {}
        Some(_) => return Err(malformed("max_cost_usd".into(), "max_cost_usd is a number")),
    }
    for (id, question) in params["questions"].as_object().into_iter().flatten() {
        let Value::Object(question) = question else {
            return Err(malformed(
                format!("questions.{id}"),
                "a question is an object",
            ));
        };
        let Some(kind) = question.get("type").and_then(Value::as_str) else {
            return Err(malformed(
                format!("questions.{id}.type"),
                "type is a string",
            ));
        };
        // What the other members must be depends on the type, so beside an
        // unknown type a malformed one is refused for the type. When every
        // member decodes, `check_question` refuses the unknown type.
        let malformed_member = |member: &str, what: &str| match QuestionType::parse(kind) {
            QuestionType::Other(name) => unknown_type(id, &name),
            _ => malformed(format!("questions.{id}.{member}"), what),
        };
        if !question.contains_key("instructions") {
            return Err(malformed_member("instructions", "instructions is required"));
        }
        if !matches!(
            question.get("criteria"),
            None | Some(Value::Null) | Some(Value::Array(_)) | Some(Value::Object(_))
        ) {
            return Err(malformed_member(
                "criteria",
                "criteria is an array or an object",
            ));
        }
    }
    for (i, item) in params["items"].as_array().into_iter().flatten().enumerate() {
        let Value::Object(item) = item else {
            return Err(malformed(format!("items[{i}]"), "an item is an object"));
        };
        if !item.get("state").is_some_and(is_state) {
            return Err(malformed(
                format!("items[{i}].state"),
                "state is a string, an object or an array",
            ));
        }
        match item.get("images") {
            None | Some(Value::Null) => {}
            Some(Value::Array(images)) => {
                for (j, image) in images.iter().enumerate() {
                    if serde_json::from_value::<Image>(image.clone()).is_err() {
                        return Err(malformed(
                            format!("items[{i}].images[{j}]"),
                            "an image is a data: URL, {content_type, base64} or {handle}",
                        ));
                    }
                }
            }
            Some(_) => {
                return Err(malformed(
                    format!("items[{i}].images"),
                    "images is an array",
                ))
            }
        }
    }
    // Every member was checked above, so this decode does not fail for any
    // reason a narrower path could name; `params` covers what is left.
    serde_json::from_str(text).map_err(|e| Refusal::invalid_params("params", e.to_string()))
}

/// Decode a request and enforce the provider's model-selection declaration.
pub fn parse_request_for(text: &str, describe: &RoleDescribe) -> Result<ClassifyRequest, Refusal> {
    let request = parse_request(text)?;
    if request.model.is_none() && !describe.declares_routed_models() {
        return Err(Refusal::invalid_params(
            "model",
            "model is required without routed_models",
        ));
    }
    Ok(request)
}

/// Check the request body's size against the module's limit. The refusal
/// names `params` and the limit: the size belongs to the request as a
/// whole, so no narrower path applies.
pub fn check_request_bytes(len: usize, limits: &Limits) -> Result<(), Refusal> {
    check_request_size(len, limits.max_request_bytes)
}

/// Check the model's catalog row: [`CatalogRow::Absent`] is `model_unknown`;
/// a row whose kind is one of [`SERVING_KINDS`] serves; a row with any other
/// kind or no kind is `model_not_classifier`. A kindless refusal names the
/// model without inventing a kind, and any other refusal names the kind the
/// row stated.
pub fn check_catalog_row(model: &str, row: CatalogRow<'_>) -> Result<(), Refusal> {
    // The shared check compares against one kind, so a serving kind is passed
    // on as the role's own word and every other row unchanged.
    let row = match row {
        CatalogRow::Kind(kind) if SERVING_KINDS.contains(&kind) => {
            CatalogRow::Kind(CLASSIFIER_KIND)
        }
        other => other,
    };
    check_row(model, row, CLASSIFIER_KIND, |model, kind| match kind {
        Some(kind) => Refusal::model_not_classifier(model, kind),
        None => {
            let mut refusal = Refusal::model_not_classifier(model, "");
            refusal.message = format!("{model} is not a classifier");
            refusal.detail.kind = None;
            refusal
        }
    })
}

/// Check every limit of `request` against the model's `role.describe` entry:
/// the batch id, question count and each question, item count, each item's
/// state and images, and `max_cost_usd`. Returns the first refusal.
///
/// This is the check of a host that does not declare `image_reference`
/// (`CONTRACT.md` §3): an image reference is refused `invalid_params`
/// naming `items[i].images[j]`, as an unsupported image. A host that
/// declares it uses [`check_request_with_references`].
pub fn check_request(request: &ClassifyRequest, model: &ModelEntry) -> Result<(), Refusal> {
    check(request, model, false)
}

/// [`check_request`] for a host that declares `image_reference`: every
/// check is the same, except that a reference's bytes are not here to
/// check. Its handle is checked now; after the host resolved the item's
/// references ([`resolve_item_images`]), [`check_resolved_item_images`]
/// runs the inline checks on the bytes. Both run before anything is written
/// or sent.
pub fn check_request_with_references(
    request: &ClassifyRequest,
    model: &ModelEntry,
) -> Result<(), Refusal> {
    check(request, model, true)
}

fn image_limits(model: &ModelEntry) -> Option<ImageLimits> {
    model
        .images
        .map(|support| ImageLimits::workers_ai(support.max))
}

fn check(request: &ClassifyRequest, model: &ModelEntry, references: bool) -> Result<(), Refusal> {
    check_batch_id(&request.batch_id)?;
    bounded(
        request.questions.len(),
        1,
        model.max_questions as usize,
        "questions",
        "questions",
    )?;
    for (id, question) in &request.questions {
        check_question(id, question)?;
    }
    bounded(
        request.items.len(),
        1,
        model.max_items as usize,
        "items",
        "items",
    )?;
    for (i, item) in request.items.iter().enumerate() {
        if !is_state(&item.state) {
            return Err(Refusal::invalid_params(
                format!("items[{i}].state"),
                "state is a string, an object or an array",
            ));
        }
        if let Some(images) = &item.images {
            let limits = image_limits(model);
            let field = format!("items[{i}].images");
            if references {
                check_unresolved_images(&model.model, &field, images, limits.as_ref())?;
            } else {
                check_images(&model.model, &field, images, limits.as_ref())?;
            }
        }
    }
    check_max_cost_usd(request.max_cost_usd.as_ref())?;
    Ok(())
}

/// Item `i`'s images as bytes, in order, for a host that declares
/// `image_reference`: each inline image decoded, each reference resolved by
/// `resolve`, which the host backs with the module that issued the handle.
/// A failure refuses the call naming `items[i].images[j]`:
/// `image_unavailable` or `image_source_unavailable`
/// ([`ResolveFailure::refusal`]). Empty when the item has no images, or
/// there is no item `i`.
pub fn resolve_item_images(
    request: &ClassifyRequest,
    i: usize,
    resolve: impl FnMut(&ImageReference) -> Result<DecodedImage, ResolveFailure>,
) -> Result<Vec<DecodedImage>, Refusal> {
    match request.items.get(i).and_then(|item| item.images.as_deref()) {
        Some(images) => resolve_images(&format!("items[{i}].images"), images, resolve),
        None => Ok(Vec::new()),
    }
}

/// The checks an inline image gets, run on item `i`'s images after the
/// host resolved them ([`resolve_item_images`]): count, content type, size
/// each and in total, against the model's limits. A refusal names
/// `items[i].images` or `items[i].images[j]`, as for an inline image.
pub fn check_resolved_item_images(
    model: &ModelEntry,
    i: usize,
    resolved: &[DecodedImage],
) -> Result<(), Refusal> {
    check_resolved_images(
        &model.model,
        &format!("items[{i}].images"),
        resolved,
        image_limits(model).as_ref(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        describe::ImageSupport,
        errors::{IMAGE_UNAVAILABLE, INVALID_PARAMS, MODEL_NOT_CLASSIFIER, MODEL_UNKNOWN},
        question::InlineImage,
    };

    fn model() -> ModelEntry {
        ModelEntry::new(
            "cloudflare-workers-ai/@cf/cloudflare/clef",
            2,
            3,
            8192,
            "api.cloudflare.com",
        )
        .with_images(ImageSupport::new(4))
    }

    fn request(items: Vec<Item>) -> ClassifyRequest {
        ClassifyRequest::new(
            "b-1",
            "cloudflare-workers-ai/@cf/cloudflare/clef",
            [("urgent".to_owned(), Question::noul("Is it urgent?"))].into(),
            items,
        )
    }

    fn field(result: Result<(), Refusal>) -> String {
        let refusal = result.unwrap_err();
        assert_eq!(refusal.code, INVALID_PARAMS);
        refusal.detail.field.unwrap()
    }

    #[test]
    fn a_state_of_null_number_or_boolean_is_refused_naming_its_index() {
        for bad in [json!(null), json!(3), json!(true)] {
            let items = vec![Item::new("ok"), Item::new(json!({"a": 1})), Item::new(bad)];
            assert_eq!(
                field(check_request(&request(items), &model())),
                "items[2].state"
            );
        }
        let items = vec![
            Item::new("s"),
            Item::new(json!({"a": 1})),
            Item::new(json!([1])),
        ];
        assert!(check_request(&request(items), &model()).is_ok());
        let refusal = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{},"items":[{"state":"s"},{"state":null}]}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.field(), Some("items[1].state"));
    }

    #[test]
    fn counts_are_refused_with_their_limit() {
        let items = (0..4).map(|i| Item::new(format!("s{i}"))).collect();
        let refusal = check_request(&request(items), &model()).unwrap_err();
        assert_eq!(refusal.field(), Some("items"));
        assert_eq!(refusal.detail.limit, Some(3));
        let mut three = request(vec![Item::new("s")]);
        for id in ["a", "b"] {
            three.questions.insert(id.into(), Question::noul("i"));
        }
        let refusal = check_request(&three, &model()).unwrap_err();
        assert_eq!(refusal.field(), Some("questions"));
        assert_eq!(refusal.detail.limit, Some(2));
        assert_eq!(field(check_request(&request(vec![]), &model())), "items");
    }

    #[test]
    fn images_are_refused_where_the_model_takes_none_or_too_many() {
        let image = Image::Inline(InlineImage::new("image/png", "AAAA"));
        let item = Item::new("s").with_images(vec![image.clone(); 5]);
        let refusal = check_request(&request(vec![item]), &model()).unwrap_err();
        assert_eq!(refusal.field(), Some("items[0].images"));
        assert_eq!(refusal.detail.limit, Some(4));
        let text_only = ModelEntry::new("typesafe/jev-1.13.0", 2, 3, 8192, "api.typesafe.ai");
        let item = Item::new("s").with_images(vec![image]);
        let refusal = check_request(&request(vec![item]), &text_only).unwrap_err();
        assert_eq!(refusal.field(), Some("items[0].images"));
        assert_eq!(refusal.detail.limit, Some(0));
        let item = Item::new("s").with_images(vec![Image::DataUrl("https://x/y.png".into())]);
        assert_eq!(
            field(check_request(&request(vec![item]), &model())),
            "items[0].images[0]"
        );
        // Malformed base64 is refused before any provider call, naming the
        // one image.
        let item = Item::new("s").with_images(vec![Image::Inline(InlineImage::new(
            "image/png",
            "not base64!",
        ))]);
        assert_eq!(
            field(check_request(&request(vec![item]), &model())),
            "items[0].images[0]"
        );
    }

    #[test]
    fn a_reference_is_refused_unless_the_host_declares_references() {
        let reference = Image::Reference(ImageReference::new("shot:1"));
        let item = Item::new("s").with_images(vec![reference.clone()]);
        let refusal =
            check_request(&request(vec![Item::new("t"), item.clone()]), &model()).unwrap_err();
        assert_eq!(refusal.code, INVALID_PARAMS);
        assert_eq!(refusal.field(), Some("items[1].images[0]"));
        let declared = request(vec![Item::new("t"), item]);
        assert_eq!(check_request_with_references(&declared, &model()), Ok(()));
        // The model's image support still applies to a reference.
        let text_only = ModelEntry::new("typesafe/jev-1.13.0", 2, 3, 8192, "api.typesafe.ai");
        let refusal = check_request_with_references(&declared, &text_only).unwrap_err();
        assert_eq!(refusal.field(), Some("items[1].images"));
        let bad =
            request(vec![Item::new("s").with_images(vec![Image::Reference(
                ImageReference::new("a/b"),
            )])]);
        assert_eq!(
            field(check_request_with_references(&bad, &model())),
            "items[0].images[0]"
        );
        let parsed = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"q":{"type":"noul","instructions":"i"}},"items":[{"state":"s","images":[{"handle":"shot:1"}]}]}"#,
        )
        .unwrap();
        assert_eq!(parsed.items[0].images.as_deref(), Some(&[reference][..]));
        let mixed = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"q":{"type":"noul","instructions":"i"}},"items":[{"state":"s","images":[{"handle":"shot:1","content_type":"image/png","base64":"AAAA"}]}]}"#,
        )
        .unwrap_err();
        assert_eq!(mixed.field(), Some("items[0].images[0]"));
    }

    #[test]
    fn resolved_bytes_get_the_inline_checks_and_failures_name_the_image() {
        let images = vec![
            Image::Inline(InlineImage::new("image/png", "AAAA")),
            Image::Reference(ImageReference::new("shot:1")),
        ];
        let declared = request(vec![Item::new("s").with_images(images)]);
        let too_big = crate::question::IMAGE_MAX_BYTES + 1;
        let resolved = resolve_item_images(&declared, 0, |_| {
            Ok(DecodedImage::new("image/png", vec![0; too_big]))
        })
        .unwrap();
        assert_eq!(resolved.len(), 2);
        let refusal = check_resolved_item_images(&model(), 0, &resolved).unwrap_err();
        assert_eq!(refusal.code, INVALID_PARAMS);
        assert_eq!(refusal.field(), Some("items[0].images[1]"));
        let refusal =
            resolve_item_images(&declared, 0, |_| Err(ResolveFailure::Unavailable)).unwrap_err();
        assert_eq!(refusal.code, IMAGE_UNAVAILABLE);
        assert_eq!(refusal.field(), Some("items[0].images[1]"));
        assert_eq!(
            resolve_item_images(&declared, 3, |_| panic!("no item 3")),
            Ok(Vec::new())
        );
    }

    #[test]
    fn batch_id_and_max_cost_are_checked() {
        let mut bad = request(vec![Item::new("s")]);
        bad.batch_id = "tab\there".into();
        assert_eq!(field(check_request(&bad, &model())), "batch_id");
        bad.batch_id = "x".repeat(129);
        assert_eq!(field(check_request(&bad, &model())), "batch_id");
        let negative =
            request(vec![Item::new("s")]).with_max_cost_usd(Number::from_f64(-1.0).unwrap());
        assert_eq!(field(check_request(&negative, &model())), "max_cost_usd");
    }

    #[test]
    fn parse_names_the_malformed_field_and_keeps_question_order() {
        let refusal = parse_request(r#"{"model":"m","questions":{},"items":[]}"#).unwrap_err();
        assert_eq!(refusal.field(), Some("batch_id"));
        let refusal = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"q":{"instructions":"i"}},"items":[]}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.field(), Some("questions.q.type"));
        let parsed = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"z":{"type":"noul","instructions":"i"},"a":{"type":"noul","instructions":"i"}},"items":[{"state":"s"}]}"#,
        )
        .unwrap();
        assert_eq!(parsed.questions.keys().collect::<Vec<_>>(), ["z", "a"]);
    }

    #[test]
    fn catalog_rows_are_pinned() {
        assert!(check_catalog_row("m", CatalogRow::Kind("decision")).is_ok());
        assert!(check_catalog_row("m", CatalogRow::Kind("classifier")).is_ok());
        let extraction = check_catalog_row("m", CatalogRow::Kind("extraction")).unwrap_err();
        assert_eq!(extraction.code, MODEL_NOT_CLASSIFIER);
        assert_eq!(extraction.detail.kind.as_deref(), Some("extraction"));
        assert_eq!(
            check_catalog_row("m", CatalogRow::Absent).unwrap_err().code,
            MODEL_UNKNOWN
        );
        let kindless = check_catalog_row("m", CatalogRow::Kindless).unwrap_err();
        assert_eq!(kindless.code, MODEL_NOT_CLASSIFIER);
        assert_eq!(kindless.detail.model.as_deref(), Some("m"));
        assert_eq!(kindless.detail.kind, None);
        let other_kind = check_catalog_row("m", CatalogRow::Kind("chat")).unwrap_err();
        assert_eq!(other_kind.code, MODEL_NOT_CLASSIFIER);
        assert_eq!(other_kind.detail.model.as_deref(), Some("m"));
        assert_eq!(other_kind.detail.kind.as_deref(), Some("chat"));
    }

    #[test]
    fn request_bytes_are_bounded() {
        let limits = Limits::new(10, 100);
        assert!(check_request_bytes(100, &limits).is_ok());
        let refusal = check_request_bytes(101, &limits).unwrap_err();
        assert_eq!(refusal.field(), Some("params"));
        assert_eq!(refusal.detail.limit, Some(100));
    }

    #[test]
    fn the_ceiling_tightens_and_never_loosens() {
        assert_eq!(effective_ceiling(Some(1.0), Some(5.0)), Some(1.0));
        assert_eq!(effective_ceiling(Some(1.0), Some(0.5)), Some(0.5));
        assert_eq!(effective_ceiling(None, Some(0.5)), Some(0.5));
        assert_eq!(effective_ceiling(Some(1.0), None), Some(1.0));
        assert_eq!(effective_ceiling(None, None), None);
    }

    #[test]
    fn a_tightened_ceiling_is_recorded_across_resends() {
        // High, then lower, then the original high again: each call records
        // its effective ceiling, so the third works under the lower value.
        let mut recorded = None;
        let mut worked_under = Vec::new();
        for sent in [5.0, 1.0, 5.0] {
            recorded = effective_ceiling(recorded, Some(sent));
            worked_under.push(recorded);
        }
        assert_eq!(worked_under, [Some(5.0), Some(1.0), Some(1.0)]);
    }

    #[test]
    fn params_is_named_only_when_no_narrower_path_applies() {
        for whole in ["", "not json", "[]", "null", "7"] {
            assert_eq!(
                parse_request(whole).unwrap_err().field(),
                Some("params"),
                "{whole:?}"
            );
        }
        // An empty object misses its first required member, which is a
        // narrower path than the request as a whole.
        assert_eq!(parse_request("{}").unwrap_err().field(), Some("batch_id"));
        // A malformed image deep in the request keeps the whole text from
        // decoding, and the refusal still names the one image.
        let refusal = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"q":{"type":"noul","instructions":"i"}},"items":[{"state":"s"},{"state":"t","images":["data:image/png;base64,AAAA",5]}]}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.field(), Some("items[1].images[1]"));
        let refusal = parse_request(
            r#"{"batch_id":"b","model":"m","questions":{"q":{"type":"noul","instructions":"i","criteria":"yes"}},"items":[{"state":"s"}]}"#,
        )
        .unwrap_err();
        assert_eq!(refusal.field(), Some("questions.q.criteria"));
    }

    #[test]
    fn an_unknown_question_type_is_named_before_its_other_members() {
        for question in [
            r#"{"type":"rank"}"#,
            r#"{"type":"rank","instructions":"i","criteria":"yes"}"#,
        ] {
            let refusal = parse_request(&format!(
                r#"{{"batch_id":"b","model":"m","questions":{{"q":{question}}},"items":[{{"state":"s"}}]}}"#
            ))
            .unwrap_err();
            assert_eq!(refusal.code, INVALID_PARAMS, "{question}");
            assert_eq!(refusal.field(), Some("questions.q.type"), "{question}");
        }
    }

    #[test]
    fn an_image_sent_as_an_array_is_refused() {
        for image in [r#"["image/png","AAAA"]"#, r#"["shot:1"]"#] {
            let refusal = parse_request(&format!(
                r#"{{"batch_id":"b","model":"m","questions":{{"q":{{"type":"noul","instructions":"i"}}}},"items":[{{"state":"s","images":[{image}]}}]}}"#
            ))
            .unwrap_err();
            assert_eq!(refusal.field(), Some("items[0].images[0]"), "{image}");
        }
    }

    #[test]
    fn an_unknown_question_type_in_a_request_is_refused_naming_its_key() {
        let mut request = request(vec![Item::new("s")]);
        request.questions.insert(
            "priority".into(),
            Question::new(crate::question::QuestionType::parse("rank"), "How urgent?"),
        );
        assert_eq!(
            field(check_request(&request, &model())),
            "questions.priority.type"
        );
    }
}
