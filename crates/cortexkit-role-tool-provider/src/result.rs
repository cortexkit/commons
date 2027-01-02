//! Opt-in `tool-result/v1` tool reply bodies, shared by providers and consumers.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};
use std::borrow::Cow;
use std::collections::HashSet;

/// A serialized reply must be strictly smaller than this bound. The daemon's
/// 4 MiB connection limit needs headroom for framing and other traffic.
pub const MAX_RESULT_BYTES: usize = 3 * 1024 * 1024;

/// The inclusive maximum model-visible size of one tool result, in bytes
/// (51,200; it was 65,536 before 0.15.38). The size is an accounting measure
/// of what a model reads, taken on the decoded body the provider sent:
/// [`model_visible_bytes`] for a `tool-result/v1` reply,
/// [`legacy_model_visible_bytes`] for any other body, and the UTF-8 length of
/// `message` for a refusal. A result must also stay within
/// [`MAX_MODEL_VISIBLE_LINES`]. It is separate from [`MAX_RESULT_BYTES`], which
/// bounds the serialized reply for transport. [`validate`] doesn't check it.
pub const MAX_MODEL_VISIBLE_BYTES: usize = 51_200;

/// The inclusive maximum model-visible line count of one tool result (2,000).
/// Lines are counted on the same parts as [`MAX_MODEL_VISIBLE_BYTES`]:
/// [`model_visible_lines`] for a `tool-result/v1` reply,
/// [`legacy_model_visible_lines`] for any other body, and [`text_lines`] of
/// `message` for a refusal. [`validate`] doesn't check it.
pub const MAX_MODEL_VISIBLE_LINES: usize = 2_000;

/// Open per-tool result-format vocabulary. Unknown strings are preserved.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum ResultFormat {
    ToolResultV1,
    Unknown(String),
}

impl ResultFormat {
    pub fn as_str(&self) -> &str {
        match self {
            Self::ToolResultV1 => "tool-result/v1",
            Self::Unknown(value) => value,
        }
    }
}

impl From<String> for ResultFormat {
    fn from(value: String) -> Self {
        match value.as_str() {
            "tool-result/v1" => Self::ToolResultV1,
            _ => Self::Unknown(value),
        }
    }
}

impl From<ResultFormat> for String {
    fn from(value: ResultFormat) -> Self {
        value.as_str().to_owned()
    }
}

/// A `tool-result/v1` reply, using MCP's CallToolResult member names.
///
/// Consumers build model input from `content` only, never from
/// `structuredContent`, which is for programs. Content order is significant;
/// keep every part, rendering unknown types as a one-line unsupported-content
/// note rather than silently dropping them. Validate before sending and after
/// receiving with [`validate`].
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ToolResult {
    pub content: Vec<ContentPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<HeldReply>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "decode_refused"
    )]
    pub refused: Option<RefusedReply>,
}

impl ToolResult {
    pub fn new(content: Vec<ContentPart>) -> Self {
        Self {
            content,
            structured_content: None,
            is_error: None,
            error_code: None,
            held: None,
            refused: None,
        }
    }

    pub fn with_structured_content(mut self, content: Map<String, Value>) -> Self {
        self.structured_content = Some(content);
        self
    }

    /// Mark an interim reply whose real answer arrives later through `late_results`.
    pub fn with_held(mut self, held: HeldReply) -> Self {
        self.held = Some(held);
        self
    }

    pub fn held(&self) -> Option<&HeldReply> {
        self.held.as_ref()
    }

    /// Mark an error with the provider's stable snake_case code.
    pub fn with_error(mut self, code: impl Into<String>) -> Self {
        self.is_error = Some(true);
        self.error_code = Some(code.into());
        self
    }

    /// Mark an error as a refusal rather than a failure of the tool. Set its
    /// ordinary error code with [`Self::with_error`].
    pub fn with_refused(mut self, refused: RefusedReply) -> Self {
        self.refused = Some(refused);
        self
    }

    /// Whether this validated result counts as a tool failure. An unknown
    /// refusal reason still means the tool did not fail.
    pub fn counts_as_tool_failure(&self) -> bool {
        self.is_error == Some(true) && self.refused.is_none()
    }
}

/// A tool call that deliberately did not run.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct RefusedReply {
    pub by: RefusedBy,
}

impl RefusedReply {
    pub fn new(by: RefusedBy) -> Self {
        Self { by }
    }
}

/// Who or what declined a tool call. Future words retain their wire value.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(from = "String", into = "String")]
#[non_exhaustive]
pub enum RefusedBy {
    Person,
    NoAnswer,
    Policy,
    Unknown(String),
}

impl RefusedBy {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Person => "person",
            Self::NoAnswer => "no_answer",
            Self::Policy => "policy",
            Self::Unknown(word) => word,
        }
    }
}

impl From<String> for RefusedBy {
    fn from(word: String) -> Self {
        match word.as_str() {
            "person" => Self::Person,
            "no_answer" => Self::NoAnswer,
            "policy" => Self::Policy,
            _ => Self::Unknown(word),
        }
    }
}

impl From<RefusedBy> for String {
    fn from(by: RefusedBy) -> Self {
        by.as_str().to_owned()
    }
}

fn decode_refused<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<RefusedReply>, D::Error> {
    let members = Map::<String, Value>::deserialize(deserializer)
        .map_err(|error| serde::de::Error::custom(format!("refused: {error}")))?;
    serde_json::from_value(Value::Object(members))
        .map(Some)
        .map_err(|error| serde::de::Error::custom(format!("refused: {error}")))
}

/// Why the call's answer arrives later through `late_results`, or its latest
/// reason in a non-terminal held update.
///
/// Reasons are open snake_case strings; unknown values are preserved.
/// [`held_reasons`] names the documented values, and [`is_person_wait`] says
/// which of them mean a person must act.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct HeldReply {
    pub reason: String,
    /// Present only on a bind declaring `call-yield/v1`; true answers a yield.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yielded: Option<bool>,
    /// Provider-owned opaque JSON object. Validate after decoding to reject
    /// non-object values without interpreting the object's members.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_held_detail"
    )]
    pub detail: Option<Value>,
}

impl HeldReply {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            yielded: None,
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: Map<String, Value>) -> Self {
        self.detail = Some(Value::Object(detail));
        self
    }

    /// Mark a running held reply as the final frame answering `tool.yield`.
    pub fn with_yielded(mut self) -> Self {
        self.yielded = Some(true);
        self
    }

    /// Validate the reason and optional opaque detail for a reply or late update.
    pub fn validate(&self) -> Result<(), ResultProblem> {
        if !is_snake_case(&self.reason) {
            return Err(problem("held.reason", "must be a nonempty snake_case code"));
        }
        if self.yielded == Some(true) && self.reason != held_reasons::RUNNING {
            return Err(problem("held.yielded", "requires held.reason running"));
        }
        if self
            .detail
            .as_ref()
            .is_some_and(|detail| !detail.is_object())
        {
            return Err(problem("held.detail", "must be a JSON object"));
        }
        Ok(())
    }
}

/// The documented `held.reason` values. The set is open: a consumer keeps any
/// other snake_case reason, shows only its interim content and never prompts
/// a person for it.
pub mod held_reasons {
    /// A person must approve the call.
    pub const CONSENT: &str = "consent";
    /// A person must finish signing in, for example in a browser.
    pub const LOGIN_HANDOFF: &str = "login_handoff";
    /// A person must sign in so the provider can capture and keep that login.
    pub const LOGIN_CAPTURE: &str = "login_capture";
    /// The call's work continues and no person needs to act. The interim
    /// content says the result will arrive later.
    pub const RUNNING: &str = "running";
}

/// Whether a held reply's reason means a person must act before the answer
/// can arrive.
///
/// True only for `consent`, `login_handoff` and `login_capture`. A consumer may
/// prompt a person, or count the call as waiting on one, only when this is
/// true. It is false for `running` and for every reason this crate does not
/// document. A consumer pulls `late_results` for every held reply either way.
/// Apply this check to the latest stated reason in cursor order: a `running`
/// update stops person-wait accounting from its `settled_at`. A terminal entry
/// ends the call regardless of that reason. Time budgets are consumer policy.
pub fn is_person_wait(reason: &str) -> bool {
    matches!(
        reason,
        held_reasons::CONSENT | held_reasons::LOGIN_HANDOFF | held_reasons::LOGIN_CAPTURE
    )
}

fn deserialize_held_detail<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    // Preserve explicit null so validation distinguishes it from an absent detail.
    Value::deserialize(deserializer).map(Some)
}

/// One ordered model-facing content part. Unknown types retain their raw JSON.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum ContentPart {
    /// Text the model sees verbatim.
    Text {
        text: String,
    },
    Image(ImageContent),
    Unknown(Value),
}

impl ContentPart {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn image(image: ImageContent) -> Self {
        Self::Image(image)
    }
}

/// An image with raw standard base64 data, never a `data:` URL.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
#[non_exhaustive]
pub struct ImageContent {
    pub mime_type: String,
    pub data: String,
    /// Positive pixel dimensions.
    pub width: u64,
    pub height: u64,
    /// Provider wording for a consumer that cannot deliver the image to its model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// Opaque provider identifier, unique within the reply when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

impl ImageContent {
    pub fn new(
        mime_type: impl Into<String>,
        data: impl Into<String>,
        width: u64,
        height: u64,
    ) -> Self {
        Self {
            mime_type: mime_type.into(),
            data: data.into(),
            width,
            height,
            alt: None,
            id: None,
        }
    }

    pub fn with_alt(mut self, alt: impl Into<String>) -> Self {
        self.alt = Some(alt.into());
        self
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = Some(id.into());
        self
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum PartRef<'a> {
    Text { text: &'a str },
    Image(&'a ImageContent),
}

impl Serialize for ContentPart {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text { text } => PartRef::Text { text }.serialize(serializer),
            Self::Image(image) => PartRef::Image(image).serialize(serializer),
            Self::Unknown(value) => value.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for ContentPart {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value.get("type").and_then(Value::as_str) {
            Some("text") => {
                #[derive(Deserialize)]
                struct Text {
                    text: String,
                }
                serde_json::from_value::<Text>(value)
                    .map(|part| Self::Text { text: part.text })
                    .map_err(serde::de::Error::custom)
            }
            Some("image") => serde_json::from_value(value)
                .map(Self::Image)
                .map_err(serde::de::Error::custom),
            Some(_) => Ok(Self::Unknown(value)),
            None => Err(serde::de::Error::custom(
                "content part type must be a string",
            )),
        }
    }
}

/// The member path and reason for a malformed `tool-result/v1` reply.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ResultProblem {
    pub member: String,
    pub reason: &'static str,
}

impl std::fmt::Display for ResultProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.member, self.reason)
    }
}

impl std::error::Error for ResultProblem {}

fn problem(member: impl Into<String>, reason: &'static str) -> ResultProblem {
    ResultProblem {
        member: member.into(),
        reason,
    }
}

/// Validate a decoded or constructed result before sending or on receipt:
/// its shape and the serialized-reply bound, [`MAX_RESULT_BYTES`]. Providers
/// exceeding that bound downsize or refuse by name, never truncate. The
/// model-visible limit, [`MAX_MODEL_VISIBLE_BYTES`], is checked separately.
pub fn validate(result: &ToolResult) -> Result<(), ResultProblem> {
    if result.content.is_empty() {
        return Err(problem("content", "must contain at least one part"));
    }
    if let Some(refused) = &result.refused {
        check_refused(
            refused,
            result.is_error == Some(true),
            result.held.is_some(),
        )?;
    }
    if let Some(held) = &result.held {
        if result.is_error == Some(true) {
            return Err(problem("held", "must not accompany isError: true"));
        }
        held.validate()?;
    }
    match (result.is_error, result.error_code.as_deref()) {
        (Some(true), None) => return Err(problem("errorCode", "required when isError is true")),
        (Some(true), Some(code)) if !is_snake_case(code) => {
            return Err(problem("errorCode", "must be a nonempty snake_case code"));
        }
        (Some(true), Some(_)) | (_, None) => {}
        (_, Some(_)) => return Err(problem("errorCode", "requires isError to be true")),
    }
    let mut ids = HashSet::new();
    for (index, part) in result.content.iter().enumerate() {
        let member = |name: &str| format!("content[{index}].{name}");
        match part {
            ContentPart::Text { .. } => {}
            ContentPart::Image(image) => {
                if image.data.is_empty() {
                    return Err(problem(member("data"), "must not be empty"));
                }
                if image.data.starts_with("data:") {
                    return Err(problem(member("data"), "must not have a data: URL prefix"));
                }
                if !is_standard_base64(&image.data) {
                    return Err(problem(member("data"), "must be raw standard base64"));
                }
                if !is_image_mime_type(&image.mime_type) {
                    return Err(problem(
                        member("mimeType"),
                        "must be image/png, image/jpeg, image/webp or image/gif",
                    ));
                }
                if image.width == 0 {
                    return Err(problem(member("width"), "must be positive pixels"));
                }
                if image.height == 0 {
                    return Err(problem(member("height"), "must be positive pixels"));
                }
                if let Some(id) = &image.id {
                    if !ids.insert(id) {
                        return Err(problem(member("id"), "must be unique within the reply"));
                    }
                }
            }
            ContentPart::Unknown(value) => match value.get("type").and_then(Value::as_str) {
                Some(kind) if kind != "text" && kind != "image" => {}
                _ => {
                    return Err(problem(
                        member("type"),
                        "Unknown must carry an unknown string type",
                    ))
                }
            },
        }
    }
    let mut size = ByteCount(0);
    serde_json::to_writer(&mut size, result)
        .map_err(|_| problem("reply", "could not serialize reply"))?;
    if size.0 >= MAX_RESULT_BYTES {
        return Err(problem("reply", "serialized reply must be under 3 MiB"));
    }
    Ok(())
}

fn check_refused(refused: &RefusedReply, is_error: bool, held: bool) -> Result<(), ResultProblem> {
    if held {
        return Err(problem("refused", "must not accompany held"));
    }
    if !is_error {
        return Err(problem("refused", "requires isError to be true"));
    }
    if !is_snake_case(refused.by.as_str()) {
        return Err(problem("refused.by", "must be a nonempty snake_case word"));
    }
    Ok(())
}

/// Read and validate only the `refused` member of a result, without requiring
/// a legacy or stored result to decode as [`ToolResult`].
pub fn read_refused(result: &Value) -> Result<Option<RefusedReply>, serde_json::Error> {
    let Some(value) = result.get("refused") else {
        return Ok(None);
    };
    let Some(refused) = decode_refused(value)? else {
        return Ok(None);
    };
    check_refused(
        &refused,
        result.get("isError").and_then(Value::as_bool) == Some(true),
        result.get("held").is_some(),
    )
    .map_err(serde::de::Error::custom)?;
    Ok(Some(refused))
}

/// Counts the bytes written to it and keeps none.
struct ByteCount(usize);

impl std::io::Write for ByteCount {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn is_snake_case(code: &str) -> bool {
    code.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && code.split('_').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

// Check the standard alphabet, padding and unused trailing bits without
// allocating a decoded image. Standard base64 uses complete four-byte groups.
fn is_standard_base64(data: &str) -> bool {
    fn sextet(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes = data.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return false;
    }
    let padding = bytes.iter().rev().take_while(|&&b| b == b'=').count();
    if padding > 2 {
        return false;
    }
    let body = &bytes[..bytes.len() - padding];
    if !body.iter().all(|&b| sextet(b).is_some()) {
        return false;
    }
    match padding {
        1 => body
            .last()
            .and_then(|&b| sextet(b))
            .is_some_and(|b| b & 3 == 0),
        2 => body
            .last()
            .and_then(|&b| sextet(b))
            .is_some_and(|b| b & 15 == 0),
        _ => true,
    }
}

/// Whether `mime_type` is one of the picture types of `tool-result/v1`.
pub fn is_image_mime_type(mime_type: &str) -> bool {
    matches!(
        mime_type,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    )
}

/// The model-visible size of a `tool-result/v1` reply, in bytes: the UTF-8
/// length of every text part plus the canonical (RFC 8785) JSON length of
/// every part of an unknown type. Image parts don't count, `alt` included, and
/// neither does `structuredContent`, which consumers never show a model. For a
/// held first reply this counts its interim `content`, not `held`. Text a
/// consumer adds when it renders the result never counts.
pub fn model_visible_bytes(result: &ToolResult) -> usize {
    result
        .content
        .iter()
        .map(|part| match part {
            ContentPart::Text { text } => text.len(),
            ContentPart::Image(_) => 0,
            ContentPart::Unknown(value) => canonical_json_len(value),
        })
        .sum()
}

/// The byte count of the [selected legacy payload](legacy_model_content).
pub fn legacy_model_visible_bytes(body: &Value) -> usize {
    legacy_model_content(body).bytes()
}

/// The model-visible line count of one text: its `\n` characters, plus one
/// when the text is non-empty and doesn't end with `\n`. Only `\n` ends a
/// line, so in `\r\n` the `\r` is an ordinary byte of the line and CRLF text
/// counts the same lines as LF text; a lone `\r` ends nothing. An empty text
/// has no lines.
pub fn text_lines(text: &str) -> usize {
    let newlines = text.bytes().filter(|&b| b == b'\n').count();
    newlines + usize::from(!text.is_empty() && !text.ends_with('\n'))
}

/// The model-visible line count of a `tool-result/v1` reply: the
/// [`text_lines`] of every text part plus one line for every part of an
/// unknown type, whose canonical JSON has no line breaks. Image parts and
/// `structuredContent` don't count. For a held first reply this counts its
/// interim `content`.
pub fn model_visible_lines(result: &ToolResult) -> usize {
    result
        .content
        .iter()
        .map(|part| match part {
            ContentPart::Text { text } => text_lines(text),
            ContentPart::Image(_) => 0,
            ContentPart::Unknown(_) => 1,
        })
        .sum()
}

/// The line count of the [selected legacy payload](legacy_model_content).
pub fn legacy_model_visible_lines(body: &Value) -> usize {
    legacy_model_content(body).lines()
}

/// The runner's fixed error for [`LegacyModelProjection::MissingOrMalformed`].
/// This message is runner-added and not included in the provider's size.
pub const NO_MODEL_FACING_CONTENT: &str = "Tool returned no model-facing content.";

/// Projection of a legacy body, not a decoded `tool-result/v1` reply.
#[derive(Debug, PartialEq)]
#[non_exhaustive]
pub enum LegacyModelProjection {
    /// Ordered model parts, with no envelope fields or program data.
    Parts(Vec<ContentPart>),
    /// Render only the fixed [`NO_MODEL_FACING_CONTENT`] error.
    MissingOrMalformed,
    /// Use the legacy adapter's media capture before limiting or rendering
    /// this payload. Do not invent dimensions or render the image as JSON.
    AdapterMediaRequired,
}

/// Borrowed model-facing selection for a legacy body. The selection never
/// copies any envelope fields outside `content`.
pub struct LegacyModelContent<'a>(LegacySelection<'a>);

enum LegacySelection<'a> {
    Text(&'a str),
    Standalone(&'a Value),
    Parts(Vec<LegacyPart<'a>>),
    MissingOrMalformed,
}

enum LegacyPart<'a> {
    Text(&'a str),
    Image(LegacyImage<'a>),
    AdapterMedia,
}

struct LegacyImage<'a> {
    mime_type: &'a str,
    data: &'a str,
    width: u64,
    height: u64,
    alt: Option<&'a str>,
    id: Option<&'a str>,
}

impl LegacyModelContent<'_> {
    /// Model-visible UTF-8 bytes. Images and malformed payloads count zero.
    pub fn bytes(&self) -> usize {
        match &self.0 {
            LegacySelection::Text(text) => text.len(),
            LegacySelection::Standalone(value) => canonical_json_len(value),
            LegacySelection::Parts(parts) => parts
                .iter()
                .filter_map(LegacyPart::text)
                .map(str::len)
                .sum(),
            LegacySelection::MissingOrMalformed => 0,
        }
    }

    /// Lines in the decoded text, or one line for standalone JSON. Images
    /// and malformed payloads count zero.
    pub fn lines(&self) -> usize {
        match &self.0 {
            LegacySelection::Text(text) => text_lines(text),
            LegacySelection::Standalone(_) => 1,
            LegacySelection::Parts(parts) => parts
                .iter()
                .filter_map(LegacyPart::text)
                .map(text_lines)
                .sum(),
            LegacySelection::MissingOrMalformed => 0,
        }
    }

    /// The text parts of a valid text-only payload, for hosts that apply
    /// their own limits only to these replies. Text is borrowed except when
    /// rendering a standalone JSON value as canonical JSON.
    pub fn text_parts(&self) -> Option<impl Iterator<Item = Cow<'_, str>>> {
        let (one, rest) = match &self.0 {
            LegacySelection::Text(text) => (Some(Cow::Borrowed(*text)), None),
            LegacySelection::Standalone(value) => {
                (Some(Cow::Owned(canonical_json_text(value))), None)
            }
            LegacySelection::Parts(parts) if parts.iter().all(|part| part.text().is_some()) => (
                None,
                Some(parts.iter().filter_map(LegacyPart::text).map(Cow::Borrowed)),
            ),
            _ => return None,
        };
        Some(one.into_iter().chain(rest.into_iter().flatten()))
    }

    /// Materialize only the selected model parts. The original body remains
    /// available separately for programs.
    pub fn into_projection(self) -> LegacyModelProjection {
        let parts = match self.0 {
            LegacySelection::Text(text) => vec![ContentPart::text(text)],
            LegacySelection::Standalone(value) => {
                vec![ContentPart::text(canonical_json_text(value))]
            }
            LegacySelection::Parts(parts) => {
                if parts
                    .iter()
                    .any(|part| matches!(part, LegacyPart::AdapterMedia))
                {
                    return LegacyModelProjection::AdapterMediaRequired;
                }
                parts
                    .into_iter()
                    .filter_map(|part| match part {
                        LegacyPart::Text(text) => Some(ContentPart::text(text)),
                        LegacyPart::Image(image) => Some(ContentPart::image(ImageContent {
                            mime_type: image.mime_type.into(),
                            data: image.data.into(),
                            width: image.width,
                            height: image.height,
                            alt: image.alt.map(str::to_owned),
                            id: image.id.map(str::to_owned),
                        })),
                        LegacyPart::AdapterMedia => None,
                    })
                    .collect()
            }
            LegacySelection::MissingOrMalformed => {
                return LegacyModelProjection::MissingOrMalformed
            }
        };
        LegacyModelProjection::Parts(parts)
    }
}

impl<'a> LegacyPart<'a> {
    fn text(&self) -> Option<&'a str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// Select the payload of a reply not decoded as `tool-result/v1`. Plain JSON
/// strings are decoded text. JSON values that aren't envelopes keep their
/// standalone canonical JSON representation. An object with any of `content`,
/// `structuredContent`, `isError`, `errorCode`, `held` or `output` is an
/// envelope; only its `content` array is eligible, and any malformed or
/// unsupported part invalidates that payload. An explicit empty array is valid.
///
/// A legacy adapter that already selects an `output` string first passes that
/// selected string instead, never as a fallback after a `content` decoding
/// failure. This helper does not opt a call in to `tool-result/v1`.
/// If the adapter expects an envelope, use [`legacy_envelope_model_content`]
/// rather than inferring standalone JSON from missing envelope members.
pub fn legacy_model_content(body: &Value) -> LegacyModelContent<'_> {
    let selection = match body {
        Value::String(text) => LegacySelection::Text(text),
        Value::Object(object)
            if [
                "content",
                "structuredContent",
                "isError",
                "errorCode",
                "held",
                "output",
            ]
            .iter()
            .any(|key| object.contains_key(*key)) =>
        {
            return legacy_envelope_model_content(body);
        }
        _ => LegacySelection::Standalone(body),
    };
    LegacyModelContent(selection)
}

/// Select `content` when the caller expects a legacy tool envelope. A body
/// without valid `content` is missing or malformed, even an empty object or a
/// value that [`legacy_model_content`] would treat as standalone text or JSON.
/// This never selects `output` or any other sibling field.
pub fn legacy_envelope_model_content(body: &Value) -> LegacyModelContent<'_> {
    LegacyModelContent(
        body.get("content")
            .and_then(Value::as_array)
            .and_then(|parts| legacy_parts(parts))
            .map_or(LegacySelection::MissingOrMalformed, LegacySelection::Parts),
    )
}

fn legacy_parts(parts: &[Value]) -> Option<Vec<LegacyPart<'_>>> {
    let mut image_ids = HashSet::new();
    parts
        .iter()
        .map(|part| match part.get("type")?.as_str()? {
            "text" => Some(LegacyPart::Text(part.get("text")?.as_str()?)),
            "image" => {
                let mime_type = part.get("mimeType")?.as_str()?;
                let data = part.get("data")?.as_str()?;
                if data.is_empty() || !is_standard_base64(data) {
                    return None;
                }
                let alt = optional_string(part.get("alt"))?;
                let id = optional_string(part.get("id"))?;
                if id.is_some_and(|id| !image_ids.insert(id)) {
                    return None;
                }
                match (part.get("width"), part.get("height")) {
                    (None, None)
                        if mime_type
                            .strip_prefix("image/")
                            .is_some_and(|subtype| !subtype.is_empty()) =>
                    {
                        Some(LegacyPart::AdapterMedia)
                    }
                    (Some(width), Some(height)) if is_image_mime_type(mime_type) => {
                        let width = width.as_u64().filter(|&width| width > 0)?;
                        let height = height.as_u64().filter(|&height| height > 0)?;
                        Some(LegacyPart::Image(LegacyImage {
                            mime_type,
                            data,
                            width,
                            height,
                            alt,
                            id,
                        }))
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

fn optional_string(value: Option<&Value>) -> Option<Option<&str>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_str().map(Some),
    }
}

/// The byte length of `value`'s RFC 8785 (JCS) serialization, whose number and
/// string formatting match ECMAScript's `JSON.stringify`, so other languages
/// count the same.
fn canonical_json_len(value: &Value) -> usize {
    struct ByteCount(usize);

    impl std::io::Write for ByteCount {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let mut count = ByteCount(0);
    serde_jcs::to_writer(&mut count, value).expect("a decoded JSON value has a canonical form");
    count.0
}

fn canonical_json_text(value: &Value) -> String {
    String::from_utf8(serde_jcs::to_vec(value).expect("a decoded JSON value has a canonical form"))
        .expect("canonical JSON is UTF-8")
}
