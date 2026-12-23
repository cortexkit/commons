//! Incremental reply parsing: chunking equivalence, provisional revisions,
//! buffering caps and linear work.

use cortexkit_rich_ui_syntax::*;
use serde_json::Value;
use std::path::Path;
use std::sync::Arc;

/// The revision for `source` fed in one chunk.
fn oneshot(source: &[u8]) -> Revision {
    let mut stream = StreamParser::new(Mode::Reply);
    stream.feed(source);
    stream.revision().clone()
}

/// Feeds `source` in chunks of the given sizes. After every feed the current
/// revision must equal the revision of the same prefix fed in one chunk
/// (`revision_at`), `feed` must return a revision exactly when it changed,
/// and `finish` must equal the one-shot parse.
fn check_chunks(
    source: &[u8],
    mode: Mode,
    chunks: &[usize],
    revision_at: &mut dyn FnMut(usize) -> Option<Revision>,
    expected: &Document,
    label: &str,
) {
    let mut stream = StreamParser::new(mode);
    let mut fed = 0;
    for &size in chunks {
        let end = (fed + size).min(source.len());
        let before = stream.revision().clone();
        let got = stream.feed(&source[fed..end]);
        fed = end;
        let now = stream.revision();
        match &got {
            Some(revision) => {
                assert_eq!(revision, now, "{label}: returned revision is current");
                assert_ne!(
                    revision, &before,
                    "{label}: unchanged revision emitted at {fed}"
                );
            }
            None => assert_eq!(
                now, &before,
                "{label}: changed revision not emitted at {fed}"
            ),
        }
        if mode == Mode::Program {
            assert!(got.is_none(), "{label}: programs are not drawn");
            assert!(now.nodes.is_empty());
        } else if let Some(expected) = revision_at(fed) {
            assert_eq!(now, &expected, "{label}: revision after {fed} bytes");
        }
    }
    assert_eq!(fed, source.len(), "{label}: chunks cover the source");
    assert_eq!(&stream.finish(), expected, "{label}: final parse");
}

/// Deterministic chunk sizes from 1 to `max`.
fn random_chunks(len: usize, seed: u64, max: usize) -> Vec<usize> {
    let mut state = seed | 1;
    let mut chunks = vec![];
    let mut total = 0;
    while total < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let size = 1 + (state as usize) % max;
        chunks.push(size);
        total += size;
    }
    chunks
}

/// Every split position, one-byte chunks, and adversarial chunkings.
fn chunkings(len: usize) -> Vec<(String, Vec<usize>)> {
    let mut all: Vec<(String, Vec<usize>)> = (0..=len)
        .map(|split| (format!("split at {split}"), vec![split, len - split]))
        .collect();
    all.push(("one-byte chunks".into(), vec![1; len]));
    for seed in [3, 0x5eed, 0xdead_beef] {
        all.push((format!("random chunks {seed}"), random_chunks(len, seed, 7)));
    }
    all.push((
        "alternating 1 and 3".into(),
        (0..len).map(|i| 1 + 2 * (i % 2)).collect(),
    ));
    all.push((
        "empty chunks between bytes".into(),
        (0..2 * len).map(|i| i % 2).collect(),
    ));
    all
}

/// Every chunking of `source` is equivalent to feeding it whole.
fn check_equivalence(source: &[u8]) {
    let label = String::from_utf8_lossy(source);
    for mode in [Mode::Reply, Mode::Program] {
        let expected = parse_bytes(source, mode);
        if let Ok(text) = std::str::from_utf8(source) {
            assert_eq!(
                parse(text, mode),
                expected,
                "{label:?}: parse and parse_bytes agree"
            );
        }
        let revisions: Vec<Revision> = if mode == Mode::Reply {
            (0..=source.len()).map(|n| oneshot(&source[..n])).collect()
        } else {
            vec![]
        };
        for (name, chunks) in chunkings(source.len()) {
            let mut at = |n: usize| revisions.get(n).cloned();
            check_chunks(
                source,
                mode,
                &chunks,
                &mut at,
                &expected,
                &format!("{label:?} {mode:?} {name}"),
            );
        }
    }
}

/// For inputs too long to try every split: every split up to `head`, every
/// split within `window` bytes of each listed `edge`, and `spread` more
/// evenly spaced; one-byte chunks are compared at the same positions.
fn check_sampled(source: &[u8], head: usize, edges: &[usize], window: usize, spread: usize) {
    let len = source.len();
    let mut positions: Vec<usize> = (0..=head.min(len)).collect();
    for &edge in edges {
        positions.extend(edge.saturating_sub(window)..=(edge + window).min(len));
    }
    positions.extend((1..=spread).map(|i| i * len / (spread + 1)));
    positions.push(len);
    positions.sort_unstable();
    positions.dedup();
    let revisions: std::collections::BTreeMap<usize, Revision> = positions
        .iter()
        .map(|&n| (n, oneshot(&source[..n])))
        .collect();
    let mut at = |n: usize| revisions.get(&n).cloned();
    let expected = parse_bytes(source, Mode::Reply);
    for &split in &positions {
        check_chunks(
            source,
            Mode::Reply,
            &[split, len - split],
            &mut at,
            &expected,
            &format!("split at {split}"),
        );
    }
    check_chunks(
        source,
        Mode::Reply,
        &vec![1; len],
        &mut at,
        &expected,
        "one-byte chunks",
    );
    check_chunks(
        source,
        Mode::Reply,
        &random_chunks(len, 7, 4096),
        &mut at,
        &expected,
        "random chunks",
    );
    let program = parse_bytes(source, Mode::Program);
    check_chunks(
        source,
        Mode::Program,
        &random_chunks(len, 11, 4096),
        &mut |_| None,
        &program,
        "program",
    );
}

fn sample_sources(name: &str) -> Vec<(String, String)> {
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("test-vectors")
            .join("rich-ui-syntax-v1")
            .join(name),
    )
    .unwrap();
    serde_json::from_slice::<Value>(&bytes).unwrap()["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| {
            (
                case["name"].as_str().unwrap().to_owned(),
                case["source"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

#[test]
fn every_vector_is_equivalent_under_every_chunking() {
    for file in [
        "refs-scan-samples-v1.json",
        "refs-scan-samples-v1.1.json",
        "refs-scan-samples-v1.2.json",
    ] {
        for (_, source) in sample_sources(file) {
            check_equivalence(source.as_bytes());
        }
    }
}

/// Inputs built to break incremental parsing, each named for the hazard.
const ADVERSARIAL: &[&str] = &[
    // Unmatched backticks enclosing complete tags.
    "`<A x={$$tc(1)} />",
    "before `<A/>` after $$tc(2)",
    "`` <B>$$tc(2)</B> ` still open\n\nnext $$tc(3)",
    "```<A/>``\n<A/>",
    // Links containing tags.
    "[<A x={$$tc(1)} />](https://x.test) $$tc(2)",
    "[see <A/> here](u) and ![alt <B/>](img.png)",
    "[unclosed <A/> label\n\n$$tc(3)",
    "[a](b <A/>) [c]d [[e]](f) [g] (h)",
    // GFM tables.
    "| a | b |\n|---|---|\n| $$tc(1) | `x|y` |\n| \\| | <A/> |\n",
    "| a |\n| not delim\n",
    "a | b\n-- | --\n1 | 2\n\nafter",
    "| a | b |\n|---|\nmismatch",
    "> | q |\n> |:-:|\n> | $$tc(4) |",
    // Block and inline transitions.
    "text\n# heading\n- item\n> quote\n```\ncode\n```\n<A>\nblock\n</A>\nafter",
    "para <A>inline</A> more\n<B/>\n<C/> trailing",
    "- item\n\n  continued\n\nnot item\n1. one\n2) two\n10. ten",
    "***\n---\n___\n* * *\n- - -\n-- x\n**bold** *em* _u_ ~~s~~",
    "# h1 #\n###### h6\n####### seven\n#nospace",
    "~~~ info `x`\ncode $$tc(1)\n~~~~\n``` a`b\n",
    "  > nested\n  > > deeper\nlazy\n\n- a\n  - b\n    - c\n- d",
    "export const x = [\n  $$tc(1)\n]\nexport let $y = 1\n  ?? 2\ntext",
    "{a\n{b}\n\n} $$tc(1) {c} \\{ $$tc(2)",
    "https://example.test/$$tc(1) <https://x.test/$$tc(2)> $$tc(3)",
    // Escaped markers.
    "\\$$tc(1) \\`code\\` \\[x](y) \\<A/> \\*em\\* $\\$tc(2) \\\nnext",
    "$$$tc(3) $$tc(04) $$tc(0) $$tc() $$tc(12",
    // Malformed tags.
    "<A x={(1)} /> <A [x] /> $$tc(1)",
    "<A x=\"unterminated />\n\n$$tc(2)",
    "</A> stray <a> lower <A>unclosed\n\n$$tc(3)",
    "<A><B>$$tc(1)</A>$$tc(2)</B>",
    "<A x={Other($$tc(2))}>$$tc(3)</A> $$tc(4)",
    "<A x='a\\q' /> <B x={'\\u{110000}'} />",
    // A blank line inside an open tag.
    "<A x={$$tc(1)}\n\nthen $$tc(2) />",
    "<A>\n\npara $$tc(1)\n\n</A>\nafter",
    "text <A>open\n\nnext $$tc(2)",
    "<A>\n  \n</A>",
    // Line endings, BOM, multibyte characters.
    "\u{feff}é $$tc(3)\r\n$$tc(4)\r$$tc(5)\r\n\r\n| a |\r\n|---|\r\n",
    "🦀 *ü* `é` [ß](ç) <A t='🦀'/>",
];

#[test]
fn adversarial_inputs_are_equivalent_under_every_chunking() {
    for source in ADVERSARIAL {
        check_equivalence(source.as_bytes());
    }
    // Invalid UTF-8 is repaired the same way for every chunking.
    check_equivalence(b"a\xffb\xe2\x82 $$tc(1) \xf0\x9f\xa6");
    check_equivalence(b"\xed\xa0\x80`x\xc3`");
}

fn texts(nodes: &[Arc<DisplayNode>], out: &mut Vec<Display>) {
    for node in nodes {
        out.push(node.kind.clone());
        texts(&node.children, out);
    }
}

fn kinds(revision: &Revision) -> Vec<Display> {
    let mut out = vec![];
    texts(&revision.nodes, &mut out);
    out
}

fn has(revision: &Revision, f: impl Fn(&Display) -> bool) -> bool {
    kinds(revision).iter().any(f)
}

fn literal_text(revision: &Revision) -> String {
    kinds(revision)
        .into_iter()
        .filter_map(|kind| match kind {
            Display::Literal(text) => Some(text),
            _ => None,
        })
        .collect()
}

#[test]
fn held_text_is_not_drawn_until_classified() {
    assert!(oneshot(b"`code").nodes.is_empty());
    // A closing run is known only once the character after it arrives.
    assert!(oneshot(b"`code`").nodes.is_empty());
    assert!(has(
        &oneshot(b"`code` "),
        |k| matches!(k, Display::Code(t) if t == "code")
    ));
    assert!(oneshot(b"[label](https://x").nodes.is_empty());
    assert!(has(&oneshot(b"[label](https://x)"), |k| matches!(
        k,
        Display::Link { image: false }
    )));
    assert!(oneshot(b"$$tc(1").nodes.is_empty());
    assert!(has(&oneshot(b"$$tc(1)"), |k| *k == Display::PendingReference));
    assert!(oneshot(b"<A x={1}").nodes.is_empty());
    assert!(oneshot(b"<A>body").nodes.is_empty());
    assert!(has(
        &oneshot(b"x <A>body</A>"),
        |k| matches!(k, Display::Tag { name, block: false, .. } if name == "A")
    ));
}

#[test]
fn ordered_lists_keep_their_start_number() {
    let ordered = kinds(&oneshot(b"3. a\n4. b\n"));
    assert!(
        ordered.contains(&Display::List { start: Some(3) }),
        "{ordered:?}"
    );
    let bullets = kinds(&oneshot(b"- a\n- b\n"));
    assert!(
        bullets.contains(&Display::List { start: None }),
        "{bullets:?}"
    );
}

#[test]
fn a_continued_paragraph_draws_its_line_break_first() {
    // The second line's start is held (it may be a heading), then examined
    // again; the line break before it must still come first.
    for (source, second) in [("a\n#b", "#b"), ("a\n-x", "-x"), ("a\n12x", "12x")] {
        let revision = oneshot(source.as_bytes());
        let paragraph = &revision.nodes[0];
        let drawn: Vec<Display> = paragraph.children.iter().map(|n| n.kind.clone()).collect();
        assert_eq!(
            drawn,
            [
                Display::Text("a".into()),
                Display::SoftBreak,
                Display::Text(second.into())
            ],
            "{source:?}"
        );
    }
}

#[test]
fn display_text_repairs_utf8_like_parse_bytes() {
    // Each maximal invalid subsequence becomes one U+FFFD, as in
    // `String::from_utf8_lossy`, so display offsets match `parse_bytes`.
    let source = b"a\xffb\xe2\x82c\xe0\x80d\xf0\x9f\xa6e\xed\xa0\x80f\xc0\xafg\xf4\x90h";
    let repaired = String::from_utf8_lossy(source);
    let revision = oneshot(source);
    let paragraph = &revision.nodes[0];
    let text: String = paragraph
        .children
        .iter()
        .map(|n| match &n.kind {
            Display::Text(t) => t.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(text, repaired);
    assert_eq!(paragraph.span, Span::new(0, repaired.len()));
    let doc = parse_bytes(source, Mode::Reply);
    assert_eq!(doc.nodes[0].span, paragraph.span);
}

#[test]
fn blank_line_resolves_held_text() {
    // Held text that never resolved is drawn as text once its block ends,
    // and the next block is not swallowed by it.
    let revision = oneshot(b"`open [x $$tc(1\n\nnext");
    let all = kinds(&revision);
    assert!(
        all.iter()
            .any(|k| matches!(k, Display::Text(t) if t == "`open [x $$tc(1")),
        "{all:?}"
    );
    assert!(
        all.iter()
            .any(|k| matches!(k, Display::Text(t) if t == "next")),
        "{all:?}"
    );
    assert_eq!(revision.nodes.len(), 2, "{all:?}");
}

#[test]
fn complete_tag_inside_unresolved_link_or_code_is_not_drawn() {
    let is_tag = |k: &Display| matches!(k, Display::Tag { .. });
    assert!(has(&oneshot(b"x <A/>"), is_tag));
    for held in [&b"[see <A/> "[..], b"`<A/> ", b"![alt <A/> ", b"[x](<A/> "] {
        let revision = oneshot(held);
        assert!(
            !has(&revision, is_tag),
            "{:?}: {revision:?}",
            String::from_utf8_lossy(held)
        );
    }
    // Once the link resolves, its label is text: labels never hold components.
    let revision = oneshot(b"[see <A/>](u) ");
    assert!(!has(&revision, is_tag), "{revision:?}");
    assert!(has(&revision, |k| matches!(k, Display::Link { .. })));
}

#[test]
fn later_bytes_reclassify_earlier_provisional_text() {
    // A closing delimiter turns drawn text into emphasis.
    assert!(!has(&oneshot(b"**bold"), |k| *k == Display::Strong));
    assert!(has(&oneshot(b"**bold** "), |k| *k == Display::Strong));
    // A delimiter row turns a drawn paragraph line into a table header.
    let before = oneshot(b"| a | b |\n");
    assert!(has(&before, |k| *k == Display::Paragraph));
    let after = oneshot(b"| a | b |\n|---|---|\n");
    assert!(!has(&after, |k| *k == Display::Paragraph));
    assert!(has(&after, |k| *k == Display::TableHead));
    // The rest of a line decides between a block and an inline tag.
    assert!(oneshot(b"<A/>").nodes.is_empty());
    assert!(has(&oneshot(b"<A/>\n"), |k| matches!(
        k,
        Display::Tag { block: true, .. }
    )));
    assert!(has(&oneshot(b"<A/> x"), |k| matches!(
        k,
        Display::Tag { block: false, .. }
    )));
}

#[test]
fn tag_props_match_the_final_parse() {
    let source = concat!(
        "Résumé\n\n",
        "<Callout title=\"Check your settings\" tone=\"warning\">\n",
        "Your settings need attention.\n",
        "</Callout>\n\n",
        "<LinkCard url=\"https://example.test/settings\" pinned ",
        "meta={{items: [-2.5, true, null, 'Settings']}} />\n",
    );
    let mut stream = StreamParser::new(Mode::Reply);
    for chunk in source.as_bytes().chunks(5) {
        stream.feed(chunk);
    }
    let revision = stream.revision().clone();
    let final_doc = stream.finish();
    for (i, expected_name, expected_props) in [
        (1, "Callout", &["title", "tone"][..]),
        (2, "LinkCard", &["url", "pinned", "meta"][..]),
    ] {
        let drawn = &revision.nodes[i];
        let stored = &final_doc.nodes[i];
        let Display::Tag {
            name, block, props, ..
        } = &drawn.kind
        else {
            panic!("expected a provisional {expected_name}, got {drawn:?}");
        };
        let Kind::Tag {
            name: final_name,
            block: final_block,
            props: final_props,
        } = &stored.kind
        else {
            panic!("expected a final {expected_name}, got {stored:?}");
        };
        assert_eq!(name, expected_name);
        assert_eq!(
            (name, block, drawn.span),
            (final_name, final_block, stored.span)
        );
        assert_eq!(props, final_props, "{name}");
        assert_eq!(
            props.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            expected_props
        );
    }
}

#[test]
fn tag_props_are_withheld_until_the_opening_line_ends() {
    // A block tag is drawn open once its opening line ends, with the props
    // the final parser reads; it was held whole until its close before 0.4.1.
    let mut stream = StreamParser::new(Mode::Reply);
    assert!(stream.feed(b"<Callout title=\"still held").is_none());
    assert!(stream.feed(b"\">").is_none());
    assert!(stream.revision().nodes.is_empty());

    let open = stream
        .feed(b"\nbody\n")
        .expect("the line break draws it open");
    assert!(has(&open, |k| matches!(
        k,
        Display::OpenTag { name, props, .. }
            if name == "Callout" && props.len() == 1 && props[0].name == "title"
    )));

    let closed = stream.feed(b"</Callout>\n").expect("closing draws the tag");
    assert!(!has(&closed, |k| matches!(k, Display::OpenTag { .. })));
    assert!(has(&closed, |k| matches!(
        k,
        Display::Tag { name, props, .. }
            if name == "Callout" && props.len() == 1 && props[0].name == "title"
    )));
}

#[test]
fn tag_props_rejection_preserves_the_final_literal_and_trailing_source() {
    for rejected in [
        r#"<Callout title="discarded" invalid=value>$$tc(41)</Callout>"#,
        r#"<Callout title="discarded" invalid={name}>$$tc(41)</Callout>"#,
        r#"<Callout title="discarded" children="explicit">$$tc(41)</Callout>"#,
    ] {
        let source = format!("Before {rejected} $$tc(42) <LinkCard title=\"Kept\" />");
        let revision = oneshot(source.as_bytes());
        let final_doc = parse(&source, Mode::Reply);
        let drawn = &revision.nodes[0].children;
        let stored = &final_doc.nodes[0].children;
        let drawn_literals: Vec<_> = drawn
            .iter()
            .filter_map(|n| match &n.kind {
                Display::Literal(text) => Some((n.span, text)),
                _ => None,
            })
            .collect();
        let stored_literals: Vec<_> = stored
            .iter()
            .filter_map(|n| match &n.kind {
                Kind::Literal(text) => Some((n.span, text)),
                _ => None,
            })
            .collect();
        assert_eq!(stored_literals.len(), 1, "{rejected}");
        assert_eq!(drawn_literals, stored_literals, "{rejected}");
        let placeholders: Vec<_> = drawn
            .iter()
            .filter_map(|n| (n.kind == Display::PendingReference).then_some(n.span))
            .collect();
        let refs: Vec<_> = final_doc.references().iter().map(|r| r.span).collect();
        assert_eq!(placeholders, refs, "{rejected}");
        let tags: Vec<_> = drawn
            .iter()
            .filter_map(|n| match &n.kind {
                Display::Tag { name, props, .. } => Some((name.as_str(), props.as_slice())),
                _ => None,
            })
            .collect();
        let Some(Kind::Tag { props, .. }) = stored.last().map(|n| &n.kind) else {
            panic!("expected a trailing LinkCard in the final tree: {stored:?}");
        };
        assert_eq!(tags, [("LinkCard", props.as_slice())], "{rejected}");
    }
}

#[test]
fn provisional_output_is_inert() {
    let source = "[click](https://dest.test/secret) <Button action={Parse($$tc(7), 'csv')} data={{rows: [$$tc(10)]}} file={File('private-path')} label=\"Preview\">Go $$tc(8)</Button> ![i](https://img.test/x.png) $$tc(9)\n";
    let revision = oneshot(source.as_bytes());
    let all = kinds(&revision);
    let strings: Vec<&str> = all
        .iter()
        .filter_map(|kind| match kind {
            Display::Text(s) | Display::Literal(s) | Display::Code(s) => Some(s.as_str()),
            Display::Tag { name, .. } => Some(name.as_str()),
            Display::CodeBlock { language } => Some(language.as_str()),
            _ => None,
        })
        .collect();
    for withheld in [
        "dest.test",
        "img.test",
        "action",
        "Parse",
        "$$tc",
        "csv",
        "private-path",
    ] {
        assert!(
            strings.iter().all(|s| !s.contains(withheld)),
            "{withheld} leaked: {strings:?}"
        );
    }
    assert!(all.contains(&Display::PendingReference));
    assert!(all.contains(&Display::Link { image: true }));
    assert!(all.iter().any(|k| matches!(
        k,
        Display::Tag { name, props, .. }
            if name == "Button" && props.len() == 1 && props[0].name == "label"
                && matches!(&props[0].value.kind, Kind::Expression(Expression::String(s)) if s == "Preview")
    )));
    // The final parse still has every reference.
    let mut stream = StreamParser::new(Mode::Reply);
    stream.feed(source.as_bytes());
    let refs: Vec<String> = stream
        .finish()
        .references()
        .into_iter()
        .map(|r| r.n)
        .collect();
    assert_eq!(refs, ["7", "10", "8", "9"]);
}

/// A held context that overflows its cap is drawn as a sanitized literal,
/// later text is drawn without waiting, and the final parse is unaffected.
fn check_cap(source: &str, context_start: usize, overflow_at: usize, literal_prefix: &str) {
    let bytes = source.as_bytes();
    assert_eq!(
        oneshot(&bytes[..overflow_at - 1]),
        oneshot(&bytes[..context_start]),
        "held, not drawn, below the cap"
    );
    let revision = oneshot(&bytes[..overflow_at]);
    let literal = literal_text(&revision);
    assert!(
        literal.starts_with(literal_prefix),
        "{:?}",
        &literal[..literal.len().min(40)]
    );
    assert!(
        literal.contains('\u{fffd}') && !literal.contains('\u{1}'),
        "control sanitized"
    );
    // The bounded state is kept, not the prefix: the next bytes are drawn.
    let more = oneshot(&[&bytes[..overflow_at], b" tail"].concat());
    assert!(
        kinds(&more)
            .iter()
            .any(|k| matches!(k, Display::Text(t) if t.contains("tail"))),
        "text after the cap is drawn"
    );
    check_sampled(bytes, 32, &[overflow_at], 3, 8);
}

#[test]
fn each_buffer_cap_overflows_to_a_provisional_literal() {
    let filler = |n: usize| "\u{1}".to_owned() + &"a".repeat(n - 1);
    // Code span: held up to the context cap.
    let code = format!("`{}` $$tc(1)", filler(STREAM_CONTEXT_BYTES + 8));
    check_cap(&code, 0, STREAM_CONTEXT_BYTES + 1, "`\u{fffd}a");
    // Link label.
    let link = format!("[{}](u) $$tc(1)", filler(STREAM_CONTEXT_BYTES + 8));
    check_cap(&link, 0, STREAM_CONTEXT_BYTES + 1, "[\u{fffd}a");
    // A tag opening holds at most its own, smaller cap.
    let opening = format!("x <A t=\"{}\" />", filler(TAG_OPENING_BYTES + 8));
    check_cap(&opening, 2, 2 + TAG_OPENING_BYTES + 1, "<A t=\"\u{fffd}a");
    // A whole tag.
    let tag = format!("x <A>{}</A>", filler(STREAM_CONTEXT_BYTES + 8));
    check_cap(&tag, 2, 2 + STREAM_CONTEXT_BYTES + 1, "<A>\u{fffd}a");
    // A pending reference holds 24 characters; the final reference is longer.
    let reference = format!("$$tc({})", "1".repeat(30));
    let revision = oneshot(&reference.as_bytes()[..PENDING_REFERENCE_CHARS]);
    assert!(revision.nodes.is_empty());
    let revision = oneshot(&reference.as_bytes()[..PENDING_REFERENCE_CHARS + 1]);
    assert_eq!(
        literal_text(&revision),
        &reference[..PENDING_REFERENCE_CHARS]
    );
    check_equivalence(reference.as_bytes());
    let refs = scan_references(&reference, Mode::Reply).references;
    assert_eq!(refs[0].n.len(), 30);
    // A line start that may still be a thematic break.
    let rule = format!("{}\u{1}\n", "-".repeat(STREAM_CONTEXT_BYTES + 4));
    let revision = oneshot(&rule.as_bytes()[..STREAM_CONTEXT_BYTES + 1]);
    assert!(literal_text(&revision).starts_with("---"));
    check_sampled(rule.as_bytes(), 16, &[STREAM_CONTEXT_BYTES], 3, 4);
    // A table header line stops being held as a header at the cap.
    let table = format!("| {} |\n|---|\n", "b".repeat(STREAM_CONTEXT_BYTES + 4));
    assert!(!has(&oneshot(table.as_bytes()), |k| *k == Display::Table));
    assert!(parse(&table, Mode::Reply)
        .nodes
        .iter()
        .any(|n| n.kind == Kind::Markdown(Markdown::Table)));
    check_sampled(table.as_bytes(), 16, &[STREAM_CONTEXT_BYTES], 3, 4);
}

#[test]
fn reply_cap_is_equivalent_for_sampled_chunkings() {
    // A two-byte scalar straddles nothing; a reference straddles the cap.
    let source = "word ".repeat((REPLY_BYTES - 10) / 5) + "ééé $$tc(1) $$tc(2)";
    assert!(source.len() > REPLY_BYTES);
    let doc = parse(&source, Mode::Reply);
    assert!(doc.shortened && doc.references().is_empty());
    check_sampled(source.as_bytes(), 64, &[REPLY_BYTES], 12, 24);
    // Bytes past the cap are not scanned.
    let mut stream = StreamParser::new(Mode::Reply);
    stream.feed(source.as_bytes());
    assert!(stream.work().scanned <= REPLY_BYTES + 3);
}

#[test]
fn programs_are_not_drawn_while_streaming() {
    let source = b"export const a = 1\n{a} $$tc(1)";
    let mut stream = StreamParser::new(Mode::Program);
    for byte in source {
        assert!(stream.feed(&[*byte]).is_none());
    }
    assert_eq!(stream.work(), Work::default());
    assert_eq!(stream.finish(), parse_bytes(source, Mode::Program));
}

/// A long, varied reply, built deterministically.
fn long_reply(target: usize) -> String {
    let parts = [
        "# Heading $$tc(1)\n\n",
        "Plain words with *emphasis*, **strong**, `code`, a [link](https://x.test) and $$tc(2).\n",
        "- item one\n- item `two`\n  - nested $$tc(3)\n\n",
        "> quoted line\n> with <A x={$$tc(4)} /> inline\n\n",
        "| a | b |\n|---|---|\n| 1 | $$tc(5) |\n\n",
        "```rust\nfn main() {}\n```\n\n",
        "<Card title=\"t\">\nbody text $$tc(6)\n</Card>\n\n",
        "braces {literal $$tc(7)} and \\*escaped\\* text_with_underscores.\n\n",
    ];
    let mut out = String::new();
    let mut i = 0;
    while out.len() < target {
        out.push_str(parts[i % parts.len()]);
        i += 1;
    }
    out
}

#[test]
fn linear_work_feeding_one_byte_at_a_time() {
    let source = long_reply(48 * 1024);
    let mut stream = StreamParser::new(Mode::Reply);
    let (mut scanned, mut reexamined) = (0usize, 0usize);
    for (i, byte) in source.as_bytes().iter().enumerate() {
        stream.feed(&[*byte]);
        let work = stream.work();
        scanned += work.scanned;
        reexamined += work.reexamined;
        let fed = i + 1;
        // Each byte is scanned once; held text is examined again only a
        // bounded number of times, plus at most one held context's worth.
        assert!(
            scanned <= fed && scanned + reexamined <= 4 * fed + STREAM_CONTEXT_BYTES,
            "linear work: {scanned} scanned and {reexamined} re-examined after {fed} bytes"
        );
    }
    assert_eq!(scanned, source.len());
    assert!(
        reexamined <= 3 * source.len(),
        "re-examined {reexamined} of {}",
        source.len()
    );
    assert_eq!(stream.finish(), parse(&source, Mode::Reply));
}

fn is_open(kind: &Display) -> bool {
    matches!(kind, Display::OpenTag { .. })
}

/// The names of the open tags drawn in `revision`, outermost first.
fn open_names(revision: &Revision) -> Vec<String> {
    kinds(revision)
        .into_iter()
        .filter_map(|kind| match kind {
            Display::OpenTag { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

/// Everything drawn under `node`, in tree order.
fn below(node: &DisplayNode) -> Vec<Display> {
    let mut out = vec![];
    texts(&node.children, &mut out);
    out
}

/// The only top-level node of `revision`, which must be an open tag.
fn sole_open(revision: &Revision) -> &DisplayNode {
    match revision.nodes.as_slice() {
        [node] if is_open(&node.kind) => node,
        other => panic!("expected one open tag: {other:?}"),
    }
}

/// The length of `source` through the end of the first `marker`.
fn through(source: &str, marker: &str) -> usize {
    source.find(marker).expect("marker in source") + marker.len()
}

/// No prefix of `source` draws a tag open.
fn never_open(source: &str) {
    for n in 0..=source.len() {
        let revision = oneshot(&source.as_bytes()[..n]);
        assert!(!has(&revision, is_open), "{source:?} at {n}: {revision:?}");
    }
}

#[test]
fn a_block_tag_draws_open_at_its_opening_line_break() {
    let source = "<Callout title=\"T\" tone=\"warning\">\nSome *body* text\n</Callout>\nafter\n";
    let bytes = source.as_bytes();
    let line = through(source, "\n");
    // Held, not drawn, until the opening line ends.
    for n in 0..line {
        assert!(oneshot(&bytes[..n]).nodes.is_empty(), "held at {n}");
    }
    let final_doc = parse(source, Mode::Reply);
    let Kind::Tag {
        props: final_props, ..
    } = &final_doc.nodes[0].kind
    else {
        panic!("{final_doc:?}");
    };
    let open = oneshot(&bytes[..line]);
    let node = sole_open(&open);
    assert!(
        matches!(&node.kind, Display::OpenTag { name, props, .. }
            if name == "Callout" && props == final_props),
        "{node:?}"
    );
    assert!(node.children.is_empty());
    assert_eq!(node.span, Span::new(0, line));

    // The body is drawn inside it by the rules for top-level text.
    let body_end = source.find("</").unwrap();
    let body = oneshot(&bytes[..body_end]);
    let drawn = below(sole_open(&body));
    assert!(drawn.contains(&Display::Paragraph), "{drawn:?}");
    assert!(drawn.contains(&Display::Emphasis), "{drawn:?}");

    // The closing tag and the rest of its line are not drawn as body text.
    let close_line = through(source, "</Callout>\n");
    for n in body_end..close_line {
        let revision = oneshot(&bytes[..n]);
        let drawn = below(sole_open(&revision));
        assert!(
            !drawn
                .iter()
                .any(|k| matches!(k, Display::Text(t) | Display::Literal(t)
                if t.contains('<') || t.contains("Callout"))),
            "at {n}: {drawn:?}"
        );
    }

    // The closing line's end classifies the tag as the final parser does.
    let closed = oneshot(&bytes[..close_line]);
    assert!(!has(&closed, is_open), "{closed:?}");
    let tag = &closed.nodes[0];
    assert!(
        matches!(&tag.kind, Display::Tag { name, block: true, props, .. }
            if name == "Callout" && props == final_props),
        "{tag:?}"
    );
    assert_eq!(tag.span, final_doc.nodes[0].span);
    check_equivalence(bytes);

    // Blanks after the opening tag still leave its line blank.
    let spaced = "<Callout>  \t\nbody\n</Callout>\n";
    let open = oneshot(&spaced.as_bytes()[..through(spaced, "\n")]);
    assert_eq!(open_names(&open), ["Callout"]);
    check_equivalence(spaced.as_bytes());
}

#[test]
fn an_opening_line_that_continues_is_held_as_before() {
    let source = "<Callout> inline\nmore\n</Callout>\n";
    never_open(source);
    for n in 0..through(source, "</Callout>") {
        assert!(
            oneshot(&source.as_bytes()[..n]).nodes.is_empty(),
            "held at {n}"
        );
    }
    assert!(has(&oneshot(source.as_bytes()), |k| matches!(
        k,
        Display::Tag { block: false, .. }
    )));
    check_equivalence(source.as_bytes());
}

#[test]
fn self_closing_and_inline_tags_are_held_until_complete() {
    for source in [
        "<Chart a=\"1\" />\nafter\n",
        "<Chart a=\"1\" />\r\nafter",
        "x <Badge>new</Badge> y\n",
        "<Badge>new</Badge>\n",
        "<Styled tone=\"x\">a\nb</Styled>\n",
        // Not at a line start, or indented as code: never a block.
        "x <Callout>\nbody\n</Callout>\n",
        "    <Callout>\nbody\n</Callout>\n",
    ] {
        never_open(source);
        check_equivalence(source.as_bytes());
    }
    // A self-closing tag still appears once its line ends.
    let chart = "<Chart a=\"1\" />\nafter\n";
    let line = through(chart, "\n");
    assert!(oneshot(&chart.as_bytes()[..line - 1]).nodes.is_empty());
    assert!(has(&oneshot(&chart.as_bytes()[..line]), |k| matches!(
        k,
        Display::Tag { name, block: true, .. } if name == "Chart"
    )));
}

#[test]
fn a_nested_block_tag_draws_open_inside_its_parent() {
    let source = concat!(
        "<Callout>\n",
        "before\n",
        "<Callout tone=\"inner\">\n",
        "inner text\n",
        "</Callout>\n",
        "after\n",
        "</Callout>\n",
    );
    let bytes = source.as_bytes();
    let nested = oneshot(&bytes[..through(source, "inner text\n")]);
    let outer = sole_open(&nested);
    let inner = outer.children.last().expect("the nested tag");
    assert!(
        matches!(&inner.kind, Display::OpenTag { props, .. } if props.len() == 1),
        "{inner:?}"
    );
    assert!(below(inner).contains(&Display::Text("inner text".into())));
    assert_eq!(open_names(&nested), ["Callout", "Callout"]);

    // The nested close classifies the nested tag; the parent stays open.
    let inner_closed = oneshot(&bytes[..through(source, "</Callout>\n")]);
    let outer = sole_open(&inner_closed);
    assert_eq!(open_names(&inner_closed), ["Callout"]);
    assert!(outer.children.iter().any(|n| matches!(
        &n.kind,
        Display::Tag { block: true, props, .. } if props.len() == 1
    )));

    let done = oneshot(bytes);
    assert!(!has(&done, is_open));
    let tags = kinds(&done)
        .iter()
        .filter(|k| matches!(k, Display::Tag { .. }))
        .count();
    assert_eq!(tags, 2);
    check_equivalence(bytes);
}

#[test]
fn an_inline_tag_in_an_open_body_is_held_until_complete() {
    let source = "<Callout>\nsee <Badge tone=\"new\">fresh</Badge> here\n</Callout>\n";
    let bytes = source.as_bytes();
    for n in through(source, "see ")..through(source, "</Badge>") {
        let revision = oneshot(&bytes[..n]);
        let drawn = below(sole_open(&revision));
        assert!(
            !drawn.iter().any(|k| matches!(k, Display::Tag { .. })
                || matches!(k, Display::Text(t) | Display::Literal(t)
                    if t.contains("Badge") || t.contains("fresh"))),
            "at {n}: {drawn:?}"
        );
    }
    let complete = oneshot(&bytes[..through(source, "</Badge>")]);
    assert!(below(sole_open(&complete)).iter().any(|k| matches!(
        k,
        Display::Tag { name, block: false, .. } if name == "Badge"
    )));
    check_equivalence(bytes);
}

#[test]
fn a_reference_in_an_open_body_is_held_then_a_placeholder() {
    let long = format!("$$tc({})", "1".repeat(30));
    let source = format!("<Callout>\nsee $$tc(7) and {long}\n</Callout>\n");
    let bytes = source.as_bytes();
    let short = oneshot(&bytes[..through(&source, "$$tc(7")]);
    let drawn = below(sole_open(&short));
    assert!(!drawn.contains(&Display::PendingReference), "{drawn:?}");
    assert!(
        !drawn
            .iter()
            .any(|k| matches!(k, Display::Text(t) if t.contains('$'))),
        "{drawn:?}"
    );
    let placed = oneshot(&bytes[..through(&source, "$$tc(7)")]);
    assert!(below(sole_open(&placed)).contains(&Display::PendingReference));

    // A possible reference is held at most 24 characters, then drawn as a
    // provisional literal, as outside a tag.
    let start = source.find(&long).unwrap();
    let held = oneshot(&bytes[..start + PENDING_REFERENCE_CHARS]);
    assert_eq!(literal_text(&held), "");
    let capped = oneshot(&bytes[..start + PENDING_REFERENCE_CHARS + 1]);
    let drawn = below(sole_open(&capped));
    assert!(
        drawn.contains(&Display::Literal(long[..PENDING_REFERENCE_CHARS].into())),
        "{drawn:?}"
    );
    check_equivalence(bytes);
}

#[test]
fn a_wrong_or_misplaced_close_ends_as_a_literal() {
    for source in [
        "<Callout>\nbody\n</Other>\nafter\n",
        "<Callout>\nbody</Callout>\nafter\n",
        "<Callout>\nbody\n</Callout> trailing\nafter\n",
    ] {
        let bytes = source.as_bytes();
        let open = oneshot(&bytes[..through(source, "body")]);
        assert_eq!(open_names(&open), ["Callout"], "{source:?}");
        let mut stream = StreamParser::new(Mode::Reply);
        stream.feed(bytes);
        let revision = stream.revision().clone();
        assert!(!has(&revision, is_open), "{source:?}: {revision:?}");
        assert!(
            !has(&revision, |k| matches!(k, Display::Tag { .. })),
            "{source:?}"
        );
        assert!(
            literal_text(&revision).starts_with("<Callout>\nbody"),
            "{source:?}: {revision:?}"
        );
        let doc = stream.finish();
        assert!(
            doc.nodes.iter().any(|n| matches!(
                &n.kind,
                Kind::Literal(t) if t.starts_with("<Callout>\nbody")
            ) || n.children.iter().any(|c| matches!(
                &c.kind,
                Kind::Literal(t) if t.starts_with("<Callout>\nbody")
            ))),
            "{source:?}: {doc:?}"
        );
        check_equivalence(bytes);
    }
}

#[test]
fn an_opening_the_parser_refuses_never_draws_open() {
    for source in [
        "<Callout title=value>\nbody\n</Callout>\n",
        "<Callout a=\"1\" a=\"2\">\nbody\n</Callout>\n",
        "<Callout [x]>\nbody\n</Callout>\n",
    ] {
        never_open(source);
        check_equivalence(source.as_bytes());
    }
}

#[test]
fn a_body_past_the_context_cap_stays_drawn_open() {
    let body = "word ".repeat(STREAM_CONTEXT_BYTES / 5 + 64);
    let source = format!("<Callout>\n{body}\n</Callout>\nafter\n");
    let bytes = source.as_bytes();
    let past = STREAM_CONTEXT_BYTES + 64;
    let revision = oneshot(&bytes[..past]);
    assert_eq!(open_names(&revision), ["Callout"]);
    assert_eq!(literal_text(&revision), "");
    // Its close can no longer be classified while streaming: it stays an
    // open tag, and what follows is drawn after it.
    let done = oneshot(bytes);
    assert_eq!(open_names(&done), ["Callout"]);
    assert_eq!(literal_text(&done), "");
    assert!(is_open(&done.nodes[0].kind));
    assert!(kinds(&done).contains(&Display::Text("after".into())));
    // The final parse has no such cap.
    assert!(matches!(
        &parse(&source, Mode::Reply).nodes[0].kind,
        Kind::Tag { name, .. } if name == "Callout"
    ));
    check_sampled(
        bytes,
        16,
        &[STREAM_CONTEXT_BYTES, source.find("</Callout>").unwrap()],
        3,
        4,
    );
}

#[test]
fn the_sixty_fifth_tag_never_draws_open() {
    // Before the block tag: 63 or 64 complete tags at top level.
    for (before, opens) in [(63, true), (64, false)] {
        let source = format!("{}<Callout>\nbody\n</Callout>\n", "<A/>\n".repeat(before));
        let at = through(&source, "body");
        assert_eq!(
            has(&oneshot(&source.as_bytes()[..at]), is_open),
            opens,
            "{before} tags before"
        );
        let limited = parse(&source, Mode::Reply)
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::LimitTags);
        assert_eq!(limited, !opens, "the final parser agrees on the count");
        check_sampled(source.as_bytes(), 8, &[at], 3, 4);
    }
    // Tags inside an open body count too, as the final parser counts them.
    for (inside, opens) in [(62, true), (63, false)] {
        let source = format!(
            "<Callout>\n{}<Callout>\ninner\n</Callout>\n</Callout>\n",
            "<A/>\n".repeat(inside)
        );
        let at = through(&source, "inner");
        let expected: &[&str] = if opens {
            &["Callout", "Callout"]
        } else {
            &["Callout"]
        };
        assert_eq!(
            open_names(&oneshot(&source.as_bytes()[..at])),
            expected,
            "{inside} tags inside"
        );
        check_sampled(source.as_bytes(), 8, &[at], 3, 4);
    }
}

#[test]
fn open_tags_are_equivalent_under_every_chunking() {
    for source in [
        "<Callout>\r\nbody\r\n</Callout>\r\nafter",
        "<Callout>\rbody\r</Callout>\rafter",
        "- item\n  <Callout>\n  body\n  </Callout>\n- next",
        "> <Callout>\n> quoted\n> </Callout>\n",
        "<Callout>\n\npara $$tc(1)\n\n</Callout>\nafter",
        "<Callout>\n`</Callout>` code\n</Callout>\n",
        "<Callout>\na < b and <lower> </ x </1\n</Callout>\n",
        "<Callout>\n<Callout>\n<Callout>\ndeep\n</Callout>\n</Callout>\n</Callout>\n",
        "<Callout>\nunclosed body $$tc(2)",
        "text\n<Callout>\nbody\n</Callout>",
        "<Callout>\n```\n</Callout>\n```\n</Callout>\n",
        "<Callout>\n| a | b |\n|---|---|\n| 1 | 2 |\n</Callout>\n",
        "<Callout>\n{braces </Callout>}\n</Callout>\n",
        "<A>\n<B>\nx\n</A>\n</B>\n",
    ] {
        check_equivalence(source.as_bytes());
    }
}

#[test]
fn a_bold_address_streams_bold() {
    let picture = oneshot(b"See **https://a.test/x** now");
    assert!(has(&picture, |kind| matches!(kind, Display::Strong)));
    assert!(!has(
        &picture,
        |kind| matches!(kind, Display::Text(text) if text.contains('*'))
    ));
}
