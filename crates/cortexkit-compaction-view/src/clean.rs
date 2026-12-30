//! A cleaned candidate for an assistant reply, with the caller's route policy.
//!
//! A model sees `§N§ ` prefixes in front of text and tool results, and starts
//! its own reply with the next number, the way the runner will number it. It
//! also copies the notation where it does not belong: after heavy drops,
//! models start writing numbers as delimiters, including broken forms such as
//! `§40827">` or `§103012$`. Left in the transcript, those reinforce
//! themselves in every later request. So the runner cleans a reply when it
//! maps it to neutral text and when it renders it. A section sign that isn't
//! such a number is the reply's own text ("§ 433 BGB") and stays. Never apply this
//! cleaning to user, notice, or tool text. Whether stored host text is also
//! cleaned is the runner's choice.
//!
//! The patterns use JavaScript regular-expression semantics so Rust and
//! JavaScript runners agree: `\s` is JavaScript's whitespace set
//! ([`is_js_space`]) and `\w` is ASCII letters, digits and underscore.
//!
//! The function returns a candidate that may be empty, such as for a reply
//! containing only its prefix. The caller applies the compaction contract's
//! empty-text policy (W4.6): use an empty candidate only on a route that accepts
//! empty text; otherwise retain the original.

const SECTION: char = '§';

/// A cleaned reply candidate, with the number the model wrote in front of it.
/// The original whitespace is not retained.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CleanedReply {
    /// The first leading prefix's number, if it fits a `u64`; otherwise
    /// `None`. Every leading prefix is stripped, but a later prefix never
    /// supplies this number. Re-prefixing with the same number reproduces the original
    /// bytes only when the reply already uses the canonical prefix and cleaning
    /// leaves the remainder unchanged. For the contract's broader original-byte
    /// preservation rule, retain and conditionally reuse the original reply.
    pub model_tag: Option<u64>,
    /// The text without tag notation, trimmed.
    pub text: String,
}

/// Return a cleaned candidate for an assistant reply. The caller applies the
/// empty-text policy described in this module; storage cleaning is optional.
/// In order: the leading prefixes are split off;
/// every remaining well-formed `§N§` is removed, with the space it would leave
/// doubled or before punctuation (`remove_mid_text_tags`); then the
/// malformed hybrids `§N">`, `§N">§` and `§N">§M§`; then a `§N` without its
/// closing sign, if it opens a reply that has no leading prefix and whitespace
/// follows, or if an improvised closer follows, which goes with it
/// ([`CLOSERS`]); then surrounding whitespace. Every other `§` belongs to the
/// text and stays: `§ 433 BGB`, `§§ 5-7`, `(§5)`, `§5.1`.
///
/// After the hybrids, this is a pair of JavaScript replaces; the first one
/// runs only when the reply began without a well-formed prefix:
///
/// ```text
/// text.replace(/^\s*§\d+(?=\s)/, "")
/// text.replace(/§\d+[$\u04A9><^~={}#@\\]/g, "")
/// ```
///
/// A whole `§N§` that only these removals put together (`§§1§2§`) goes too,
/// one after the other from the left.
pub fn clean_reply(text: &str) -> CleanedReply {
    clean_reply_for_plan(crate::PLAN_VERSION, text).expect("the current plan version cleans")
}

/// [`clean_reply`] as plan version `plan_version` cleaned. Plan version 3 and
/// earlier remove a mid-text tag alone and keep the spaces around it, byte for
/// byte as before; 4 and 5 drop the space the removal would leave doubled or
/// before punctuation. All of them also remove every dangling `§N` and every
/// remaining `§`, which takes section references out of a reply; version 6
/// keeps those. `None` for a version newer than this library.
///
/// The older versions exist only to reproduce bytes recorded before a runner
/// adopted a newer one: a resumed run's requests, and offline checks that rebuild
/// recorded requests. Never use them for a new render or a served read; those
/// use [`clean_reply`].
pub fn clean_reply_for_plan(plan_version: u32, text: &str) -> Option<CleanedReply> {
    let (model_tag, rest) = split_leading(text);
    let rest = match plan_version {
        0..=3 => remove_matches(rest, well_formed_pair),
        4..=6 => remove_mid_text_tags(rest),
        _ => return None,
    };
    let rest = remove_matches(&rest, malformed_hybrid);
    let rest: String = if plan_version <= 5 {
        remove_matches(&rest, dangling_open)
            .chars()
            .filter(|&c| c != SECTION)
            .collect()
    } else {
        // A reply that begins with its own well-formed number has used up the
        // notation: a `§5 ` behind it is text.
        let prefixed = well_formed_pair(text).is_some();
        let rest = if prefixed {
            &rest
        } else {
            without_opening_number(&rest)
        };
        let mut rest = remove_matches(rest, improvised_tag);
        // Taking one tag out of `§§1§2§` leaves another whole one.
        while let Some(at) = whole_tag(&rest) {
            rest.replace_range(at, "");
        }
        rest
    };
    Some(CleanedReply {
        model_tag,
        text: rest.trim_matches(is_js_space).to_owned(),
    })
}

/// Split the well-formed prefixes a model wrote at the start (`§N§`, each
/// followed by any whitespace, as often as repeated) from the text. Returns
/// the number of the first prefix, the model's own tag (W4.6), and the rest.
/// When that first number does not fit a `u64`, the model named no valid
/// tag and the result is `None`: a later prefix never stands in for it.
/// Every leading prefix is stripped either way.
pub fn split_leading(text: &str) -> (Option<u64>, &str) {
    let mut rest = text;
    let mut first = None;
    let mut seen = false;
    while let Some(length) = well_formed_pair(rest) {
        if !seen {
            seen = true;
            first = rest[SECTION.len_utf8()..length - SECTION.len_utf8()]
                .parse()
                .ok();
        }
        rest = rest[length..].trim_start_matches(is_js_space);
    }
    (first, rest)
}

/// JavaScript's `\s` (and what `String.prototype.trim` removes): ECMAScript
/// WhiteSpace and LineTerminator. It differs from Rust's `char::is_whitespace`
/// by including U+FEFF and leaving out U+0085.
pub fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JavaScript's `\w`.
fn is_js_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The punctuation a removed tag's preceding space is dropped before.
const CLOSING: [char; 8] = ['.', ',', ';', ':', '!', '?', ')', ']'];

/// Remove every well-formed `§N§` after the leading prefixes, and the space a
/// removal would otherwise leave doubled or in front of punctuation. As one
/// global JavaScript replace with `""`:
///
/// ```text
/// /(?: §\d+§)+(?=[.,;:!?)\]])|(?<= )§\d+§ |§\d+§/g
/// ```
///
/// - A run of tags, each after one space, right before closing punctuation
///   goes with those spaces: `see §3§.` becomes `see.`.
/// - A tag with a space on both sides in the original text goes with the
///   space after it: `the file §4§ holds it` becomes `the file holds it`.
/// - Any other tag goes alone, so text next to it stays as written: adjacent
///   tags, a tag beside a newline or another character, and the model's own
///   spacing elsewhere.
///
/// "Space" is U+0020 only; newlines and other whitespace are never removed.
/// Broken tag forms are left to the later passes, unchanged.
fn remove_mid_text_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with(' ') {
            if let Some(length) = spaced_tags_before_closing(rest) {
                at += length;
                continue;
            }
            out.push(' ');
            at += 1;
            continue;
        }
        if let Some(length) = well_formed_pair(rest) {
            // JavaScript's lookbehind reads the original text, not the output.
            let spaced_before = text[..at].ends_with(' ');
            let spaced_after = rest[length..].starts_with(' ');
            at += length + usize::from(spaced_before && spaced_after);
            continue;
        }
        let next = rest.chars().next().expect("not at the end");
        out.push(next);
        at += next.len_utf8();
    }
    out
}

/// `(?: §\d+§)+(?=[.,;:!?)\]])`: the longest run of tags each after one
/// space, if closing punctuation follows it.
fn spaced_tags_before_closing(text: &str) -> Option<usize> {
    let mut length = 0;
    let mut matched = None;
    while let Some(after_space) = text[length..].strip_prefix(' ') {
        let Some(pair) = well_formed_pair(after_space) else {
            break;
        };
        length += 1 + pair;
        if text[length..].starts_with(CLOSING) {
            matched = Some(length);
        }
    }
    matched
}

/// Remove every non-overlapping match, scanning left to right as a global
/// JavaScript `replace` does. Each pattern starts with `§`, so only positions
/// holding one are tried; `matcher` gets the text from there and returns the
/// match's length in bytes.
fn remove_matches(text: &str, matcher: fn(&str) -> Option<usize>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(SECTION) {
        out.push_str(&rest[..start]);
        let at = &rest[start..];
        match matcher(at) {
            Some(length) => rest = &at[length..],
            None => {
                out.push(SECTION);
                rest = &at[SECTION.len_utf8()..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The length of a run of ASCII digits at the start of `text`.
fn digits(text: &str) -> usize {
    text.bytes().take_while(u8::is_ascii_digit).count()
}

/// `§\d+§`
fn well_formed_pair(text: &str) -> Option<usize> {
    let after_open = text.strip_prefix(SECTION)?;
    let count = digits(after_open);
    if count == 0 {
        return None;
    }
    after_open[count..].strip_prefix(SECTION)?;
    Some(2 * SECTION.len_utf8() + count)
}

/// `§\d+">(?:§(?:\d+§)?)?`
fn malformed_hybrid(text: &str) -> Option<usize> {
    let after_open = text.strip_prefix(SECTION)?;
    let count = digits(after_open);
    if count == 0 {
        return None;
    }
    let after_quote = after_open[count..].strip_prefix("\">")?;
    let mut length = SECTION.len_utf8() + count + 2;
    if let Some(after_section) = after_quote.strip_prefix(SECTION) {
        length += SECTION.len_utf8();
        let inner = digits(after_section);
        if inner > 0 && after_section[inner..].starts_with(SECTION) {
            length += inner + SECTION.len_utf8();
        }
    }
    Some(length)
}

/// `§\d+(?!\d)(?!\.\d)[^\s§\w.]?`
fn dangling_open(text: &str) -> Option<usize> {
    let after_open = text.strip_prefix(SECTION)?;
    let count = digits(after_open);
    if count == 0 {
        return None;
    }
    let after_digits = &after_open[count..];
    let mut chars = after_digits.chars();
    let next = chars.next();
    // A decimal section reference (`§5.1`) is not a tag: backtracking over
    // fewer digits would leave a digit next, which the pattern also refuses.
    if next == Some('.') && chars.next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let closer = next
        .filter(|&c| !is_js_space(c) && c != SECTION && !is_js_word(c) && c != '.')
        .map_or(0, char::len_utf8);
    Some(SECTION.len_utf8() + count + closer)
}

/// What a model has put where a tag's closing `§` belongs. A list, not
/// "anything that isn't a word", because punctuation, brackets, dashes and
/// Markdown marks also follow a real section reference: `§5, §6`, `(§5)`,
/// `§5-7`, `**§5**`.
const CLOSERS: [char; 12] = [
    '$', '\u{04A9}', '>', '<', '^', '~', '=', '{', '}', '#', '@', '\\',
];

/// `§\d+[$\u04A9><^~={}#@\\]`
fn improvised_tag(text: &str) -> Option<usize> {
    let after_open = text.strip_prefix(SECTION)?;
    let count = digits(after_open);
    if count == 0 {
        return None;
    }
    let closer = after_open[count..].chars().next()?;
    CLOSERS
        .contains(&closer)
        .then(|| SECTION.len_utf8() + count + closer.len_utf8())
}

/// Where the first well-formed `§N§` stands, if there is one.
fn whole_tag(text: &str) -> Option<std::ops::Range<usize>> {
    text.match_indices(SECTION)
        .find_map(|(at, _)| Some(at..at + well_formed_pair(&text[at..])?))
}

/// The text without a `§N` that opens it, if whitespace follows the number:
/// the prefix of a reply whose model left the closing sign out.
fn without_opening_number(text: &str) -> &str {
    let opened = text.trim_start_matches(is_js_space);
    let Some(after_open) = opened.strip_prefix(SECTION) else {
        return text;
    };
    let after = &after_open[digits(after_open)..];
    if after.len() < after_open.len() && after.starts_with(is_js_space) {
        after
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    //! Compatibility cases for JavaScript-style reply cleaning, including
    //! replies with empty text.

    use super::*;

    fn clean(text: &str) -> String {
        clean_reply(text).text
    }

    #[test]
    fn dangling_openers_go_with_their_improvised_closer() {
        for version in [5, crate::PLAN_VERSION] {
            let clean = |text| clean_reply_for_plan(version, text).unwrap().text;
            assert_eq!(clean("§103012$ Fixed it"), "Fixed it");
            assert_eq!(clean("§11865\u{04A9} done"), "done");
            assert_eq!(clean("§42 files changed"), "files changed");
            assert_eq!(clean("mid §11865\u{04A9} text"), "mid  text");
        }
    }

    #[test]
    fn section_references_stay_from_plan_version_6() {
        // The text, what versions 4 and 5 made of it, and what 6 does.
        for (text, before, now) in [
            ("§ 433 BGB regelt den Kauf", "433 BGB regelt den Kauf", None),
            ("Nach § 433 Abs. 1 BGB", "Nach  433 Abs. 1 BGB", None),
            ("Nach §433 BGB", "Nach  BGB", None),
            ("vgl. §§ 5-7 und §§ 812 ff.", "vgl.  5-7 und  812 ff.", None),
            ("§5a gilt, §5 Abs. 2 nicht", "a gilt,  Abs. 2 nicht", None),
            ("as (§5) says, §5, §6 and §7.", "as ( says,   and .", None),
            ("see **§5** and `§6`", "see *** and `", None),
            ("§5.1 cites; see §123.45.", "5.1 cites; see 123.45.", None),
            ("under §2-101 UCC", "under 101 UCC", None),
            ("§5: Pflichten", "Pflichten", None),
            ("end §12", "end", None),
            ("§12.", ".", None),
            ("the § sign", "the  sign", None),
            ("第§5条", "第", None),
            ("§", "", None),
            ("§5", "", None),
            ("§§", "", None),
            ("§42important", "important", None),
            // The model's own number first: the second one is its text.
            (
                "§12§ §5 of the contract",
                "of the contract",
                Some("§5 of the contract"),
            ),
            ("§12§ § 433 BGB", "433 BGB", Some("§ 433 BGB")),
            // Its number without the closing sign, which can't be told from a
            // reference that opens the reply.
            (
                "§5 of the contract",
                "of the contract",
                Some("of the contract"),
            ),
            ("\n§12\tDone, see §3$.", "Done, see .", Some("Done, see .")),
            // Copied notation still goes.
            ("a §3§ b §4\"> c §5=d", "a b  c d", Some("a b  c d")),
            ("§5§", "", Some("")),
        ] {
            let at = |version| clean_reply_for_plan(version, text).unwrap().text;
            assert_eq!(at(5), before, "{text}");
            assert_eq!(at(4), before, "{text}");
            assert_eq!(at(6), now.unwrap_or(text), "{text}");
        }
        assert_eq!(clean_reply("§12§ §5 of it").model_tag, Some(12));
        assert_eq!(clean_reply("§12 Done").model_tag, None);
    }

    #[test]
    fn decimal_section_references_kept_only_their_numbers_until_version_5() {
        let clean = |text| clean_reply_for_plan(5, text).unwrap().text;
        assert_eq!(
            clean("§12.3 cites the specification; see §123.45 and §5.1."),
            "12.3 cites the specification; see 123.45 and 5.1."
        );
        assert_eq!(
            clean("§123.45 begins this citation"),
            "123.45 begins this citation"
        );
        assert_eq!(clean("§12."), ".");
        assert_eq!(clean("end §12"), "end");
        assert_eq!(clean("§12 before"), "before");
    }

    #[test]
    fn cleaned_text_holds_no_whole_tag_and_other_text_is_only_trimmed() {
        // Every text of up to five of these pieces.
        let pieces = ["§", "5", "12", " ", "$", "\">", "a", "."];
        let mut texts = vec![String::new()];
        let mut longest = texts.clone();
        for _ in 0..5 {
            longest = longest
                .iter()
                .flat_map(|text| pieces.iter().map(move |piece| format!("{text}{piece}")))
                .collect();
            texts.extend_from_slice(&longest);
        }
        for text in &texts {
            let cleaned = clean(text);
            assert_eq!(whole_tag(&cleaned), None, "{text:?}");
            // A `§` in front of anything but a number is never notation.
            let notation = text
                .match_indices(SECTION)
                .any(|(at, sign)| digits(&text[at + sign.len()..]) > 0);
            if !notation {
                assert_eq!(cleaned, text.trim_matches(is_js_space), "{text:?}");
            }
        }
        assert_eq!(clean("a §§1§2§ b"), "a  b");
    }

    #[test]
    fn well_formed_pairs_go_anywhere() {
        assert_eq!(clean("§42§ hi"), "hi");
        assert_eq!(clean("before §12§ after"), "before after");
        assert_eq!(clean("§2030§ §2030§ Run"), "Run");
        assert_eq!(
            clean("Looking at §40827§ the result is X"),
            "Looking at the result is X"
        );
        assert_eq!(clean("2030  §42§ Hello"), "2030  Hello");
    }

    #[test]
    fn a_removed_tag_leaves_no_doubled_space_or_space_before_punctuation() {
        assert_eq!(clean("the file §4§ holds it"), "the file holds it");
        for closing in [".", ",", ";", ":", "!", "?", ")", "]"] {
            assert_eq!(
                clean(&format!("see §3§{closing} x")),
                format!("see{closing} x")
            );
        }
        assert_eq!(clean("x §3§ §4§."), "x.");
        assert_eq!(clean("a §3§ §4§ b"), "a b");
        assert_eq!(clean("a §3§  b"), "a  b");
    }

    #[test]
    fn plan_version_3_keeps_the_spaces_around_a_removed_tag() {
        let at = |version, text| clean_reply_for_plan(version, text).unwrap().text;
        assert_eq!(at(3, "the file §4§ holds it"), "the file  holds it");
        assert_eq!(at(3, "see §3§."), "see .");
        assert_eq!(at(2, "see §3§."), "see .");
        assert_eq!(at(4, "see §3§."), "see.");
        assert_eq!(
            clean_reply_for_plan(crate::PLAN_VERSION, "a §3§ b"),
            Some(clean_reply("a §3§ b"))
        );
        assert_eq!(at(5, "see §3§."), "see.");
        assert_eq!(at(6, "see §3§."), "see.");
        assert_eq!(
            clean_reply_for_plan(crate::PLAN_VERSION + 1, "see §3§."),
            None
        );
        // Everything but the space rule is the same in both versions.
        assert_eq!(
            clean_reply_for_plan(3, "§12§ §13§ x §5\">§6§ y")
                .unwrap()
                .model_tag,
            Some(12)
        );
    }

    #[test]
    fn whitespace_the_rule_does_not_cover_stays() {
        // The model's own spacing, newlines, other whitespace, adjacent
        // tags and broken forms keep what removal left before.
        assert_eq!(
            clean("model  wrote  doubles §3§ here"),
            "model  wrote  doubles here"
        );
        assert_eq!(clean("word  §3§ next"), "word  next");
        assert_eq!(clean("line §3§\nnext"), "line \nnext");
        assert_eq!(clean("line\n§3§ next"), "line\n next");
        assert_eq!(clean("a\t§3§\tb"), "a\t\tb");
        assert_eq!(clean("a\u{a0}§3§\u{a0}b"), "a\u{a0}\u{a0}b");
        assert_eq!(clean("a §3§§4§ b"), "a  b");
        assert_eq!(clean("see §3§§4§."), "see .");
        assert_eq!(clean("mid §11865\">§ text"), "mid  text");
        assert_eq!(clean("see §12$."), "see .");
        assert_eq!(clean("§3§ start"), "start");
        assert_eq!(clean("end §3§"), "end");
    }

    #[test]
    fn malformed_hybrids_go() {
        assert_eq!(
            clean("Hello §40827\">Result confirmed"),
            "Hello Result confirmed"
        );
        assert_eq!(clean("§15298\">§15298§ "), "");
    }

    #[test]
    fn bare_digits_stay() {
        assert_eq!(
            clean("2030  2030  2030\u{00B0} Run clippy"),
            "2030  2030  2030\u{00B0} Run clippy"
        );
        assert_eq!(
            clean("99  Actually executing now. Running fmt:"),
            "99  Actually executing now. Running fmt:"
        );
    }

    #[test]
    fn a_reply_of_only_its_prefix_cleans_to_empty() {
        assert_eq!(clean("§58§"), "");
        assert_eq!(clean("§42§ "), "");
        assert_eq!(clean("   "), "");
    }

    #[test]
    fn the_model_tag_is_the_first_leading_number() {
        let cleaned = clean_reply("§12§ §14§ Done. §3§ was the old read.");
        assert_eq!(cleaned.model_tag, Some(12));
        assert_eq!(cleaned.text, "Done. was the old read.");
        assert_eq!(clean_reply("Done §12§").model_tag, None);
        assert_eq!(clean_reply("§12 open").model_tag, None);
    }

    #[test]
    fn a_correct_self_tag_renders_back_byte_for_byte() {
        let written = "§12§ Done.";
        let cleaned = clean_reply(written);
        assert_eq!(
            format!("{}{}", crate::tags::tag_prefix(12), cleaned.text),
            written
        );
    }

    #[test]
    fn javascript_whitespace_is_trimmed_and_nel_is_not() {
        assert_eq!(clean("\u{FEFF}§3§\u{FEFF}hi\u{FEFF}"), "hi");
        assert_eq!(clean("hi\u{0085}"), "hi\u{0085}");
    }
}
