//! Shared-cutter checks, separate from the kit's observations of a runner at
//! model ingress. A typed result keeps program data on both size paths.

use cortexkit_role_llm_runner::tool_result_limit::{cut, ResultCut};
use cortexkit_role_tool_provider::result::{ContentPart, ImageContent, ToolResult};
use serde_json::json;

#[test]
fn typed_result_cut_preserves_program_data_media_order_and_error_code() {
    let image = ContentPart::image(ImageContent::new("image/png", "AA==", 1, 1));
    let text = |value: &str| ContentPart::text(value);
    let at_limit = "x".repeat(51_200);
    let over_limit = format!("{at_limit}x");
    let note = text("\n[The runner cut this result: 1 more line (5 bytes) was left out.]");
    for (parts, expected, counts) in [
        (vec![], vec![], None),
        (vec![image.clone()], vec![image.clone()], None),
        (
            vec![text("hello world"), image.clone()],
            vec![text("hello world"), image.clone()],
            None,
        ),
        (
            vec![text(&at_limit), image.clone()],
            vec![text(&at_limit), image.clone()],
            None,
        ),
        (
            vec![text(&over_limit), image.clone(), text("tail")],
            vec![text(&at_limit), image.clone(), note],
            Some(ResultCut::new(1, 5)),
        ),
    ] {
        for size in [None, Some(1), Some(61_440)] {
            let mut answer = ToolResult::new(parts.clone()).with_error("scripted_failure");
            let program_data = size.map(|size| {
                json!({"fixture": "program-only", "text": "p".repeat(size)})
                    .as_object()
                    .unwrap()
                    .clone()
            });
            if let Some(data) = &program_data {
                answer = answer.with_structured_content(data.clone());
            }
            assert_eq!(cut(&mut answer), counts);
            assert!(
                answer.content == expected,
                "the cut changed the expected parts"
            );
            assert!(
                answer.structured_content == program_data,
                "the cut changed program data"
            );
            assert_eq!(answer.is_error, Some(true));
            assert_eq!(answer.error_code.as_deref(), Some("scripted_failure"));
        }
    }
}
