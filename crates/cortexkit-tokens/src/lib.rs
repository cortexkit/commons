//! Token counts that every CortexKit module computes the same way.
//!
//! In CortexKit, a *runner* is the module that renders each model request and
//! holds every message part's full content. A *compaction provider* is a
//! module that rewrites a session's history (dropping or summarizing old
//! parts) and sees only references and sizes. The runner counts each part
//! once with this crate and sends the counts; the provider counts the text it
//! writes itself with the same crate. Both sides then use the same per-part
//! content-cost convention; how a whole request is framed and re-rendered
//! remains the caller's responsibility.
//!
//! - [`count`]: content tokens of a text for a tokenizer [`Family`], with no
//!   message frame. Each family is an offline reconstruction of one provider
//!   tokenizer, and no correction ratio is applied on top.
//! - [`Vocabulary`]: the same counts from a vocabulary that the caller holds
//!   and can free again.
//! - [`family_for_model`]: which family to count a model's text with, from
//!   name rules. An unrecognized model gets o200k as a stand-in, marked as
//!   not exact.
//! - [`image`]: an estimate of what one image costs the model that reads it.
//! - [`reasoning`]: what a step's reasoning costs when it is sent again, which
//!   no tokenizer can see when the reasoning is encrypted.
//!
//! Counts are comparable only under the same [`Family::token_family`] label,
//! which names the family and its counting revision. Callers store the label
//! next to their counts.
//!
//! Each family's vocabulary is behind a cargo feature (all on by default), so
//! a runner can build only the families it serves; [`count`] returns `None`
//! for a family that isn't built in. o200k is always built.

// The tokenizer is upstream code kept whole, so updating it stays a copy.
// This crate exposes only counts, so upstream's encode paths and a few
// helpers are unused here.
#[allow(dead_code, unused_imports)]
mod utok;

pub mod family;
pub mod image;
pub mod reasoning;

pub use family::{Family, FamilyChoice, family_for_model};

/// Content tokens of `text` for `family`: the text alone, with no special
/// tokens and no message frame around it. `None` when `family`'s vocabulary
/// isn't built into this binary (see [`Family::is_built`]).
///
/// For the Claude families the count is a reconstructed single-user-message
/// count minus its fixed message overhead, so the generation's boundary and
/// whitespace behaviour remains (for example, empty text costs one token
/// under v3 and v4.7 and none under v5). It is not a boundary-independent
/// tokenization of arbitrary fragments.
pub fn count(family: Family, text: &str) -> Option<u64> {
    family
        .is_built()
        .then(|| u64::from(family.encoding().count(text)))
}

/// One family's vocabulary, held only as long as it's needed.
///
/// [`count`] decodes a vocabulary at its first use and keeps it until the
/// process ends, which suits a program that counts all the time. This one is
/// freed when it's dropped, for a program that counts now and then: o200k
/// takes 6 MB, and loading it takes about 35 ms, so load it once for a piece
/// of work and not for each text. The counts are the same.
///
/// Each thread that counts also keeps a small table of recent pieces
/// (384 KiB; 288 KiB for Gemini's family), which stays until the thread ends.
pub struct Vocabulary {
    family: Family,
    table: utok::Table,
}

impl Vocabulary {
    /// Decodes `family`'s vocabulary. `None` when it isn't built into this
    /// binary (see [`Family::is_built`]).
    pub fn load(family: Family) -> Option<Self> {
        family.is_built().then(|| Self {
            family,
            table: utok::Table::load(family.encoding()),
        })
    }

    pub fn family(&self) -> Family {
        self.family
    }

    /// What [`count`] gives for this family.
    pub fn count(&self, text: &str) -> u64 {
        u64::from(self.table.count(text))
    }
}

impl std::fmt::Debug for Vocabulary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Vocabulary").field(&self.family).finish()
    }
}

#[cfg(all(test, not(feature = "claude")))]
mod without_a_family {
    use super::{Family, Vocabulary, count};

    #[test]
    fn a_family_left_out_of_the_build_has_no_count() {
        assert!(!Family::ClaudeV5.is_built());
        assert_eq!(count(Family::ClaudeV5, "hello"), None);
        assert!(Vocabulary::load(Family::ClaudeV5).is_none());
        assert!(count(Family::O200k, "hello").is_some());
    }
}

#[cfg(test)]
mod owned_vocabulary {
    use super::{Family, Vocabulary, count};

    #[test]
    fn a_loaded_vocabulary_counts_as_the_shared_one_does() {
        let corpus: Vec<String> =
            serde_json::from_str(include_str!("../fixtures/corpus.json")).unwrap();
        let edges = ["", " ", "\n\n\n", "caf\u{65}\u{301}", "a\u{a0}"].map(String::from);
        let texts: Vec<String> = corpus.into_iter().chain(edges).collect();
        assert!(texts.len() > 10);
        for family in Family::ALL.into_iter().filter(|family| family.is_built()) {
            // Dropped and loaded again, so that nothing a thread remembers of
            // the first one can answer for the second.
            for _ in 0..2 {
                let vocabulary = Vocabulary::load(family).unwrap();
                assert_eq!(vocabulary.family(), family);
                for text in &texts {
                    assert_eq!(
                        Some(vocabulary.count(text)),
                        count(family, text),
                        "{family:?} {text:?}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod revision_pins {
    //! Sample counts per family under its current counting revision. A
    //! change that moves any of these numbers changes what a stored count
    //! means, so it must bump that family's `Family::revision` before the pin
    //! here is updated; callers then see a new label and recompute. One text
    //! per family is a regression guard, not proof that every input counts
    //! the same.

    use super::{Family, count};

    const SAMPLE: &str = "fn main() {\n    println!(\"Héllo, wörld — 你好, 1234567 tokens!\");\n}\n\nThe QUICK brown fox's tail isn't here.";

    /// Families left out of the build are skipped; CI runs this with
    /// `--all-features` so every pin is checked.
    #[test]
    fn sample_counts_are_pinned_per_revision() {
        let pins: Vec<(String, u64)> = Family::ALL
            .into_iter()
            .filter_map(|family| Some((family.token_family(), count(family, SAMPLE)?)))
            .collect();
        let expected: Vec<(String, u64)> = [
            ("o200k/1", 34),
            ("cl100k/1", 36),
            ("claude-v3/1", 42),
            ("claude-v47/1", 53),
            ("claude-v5/1", 53),
            ("claude-v5-sonnet/1", 53),
            ("qwen3/1", 42),
            ("deepseek-v3/1", 36),
            ("kimi-k2/1", 35),
            ("glm5/1", 36),
            ("gemini/1", 44),
        ]
        .into_iter()
        .filter(|(name, _)| {
            Family::from_token_family(name).is_some_and(|(family, _)| family.is_built())
        })
        .map(|(name, count)| (name.to_owned(), count))
        .collect();
        assert_eq!(pins, expected);
    }
}
