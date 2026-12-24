# Saved tool output samples

A runner that declares `saved_output` saves the whole text of a cut tool
result in a file (CONTRACT §11.3.1, "The saved output"). A tool provider,
which may be written in another language, finds that file again. These samples
pin what both have to agree on. Their values were computed outside this crate.

| File | Holds |
| --- | --- |
| `names.json` | the names of session folders and files, with the exact text that is hashed |
| `notes.json` | the note that names the file, with its date |
| `texts.json` | how the result's text parts become the text of the file, and when a line is very long |

A file lies at
`<CortexKit data folder>/tool-outputs/<runner's module id>/<session folder>/<file>`.
The paths in `notes.json` are only examples of a path's form; their last two
names are shorter than real ones.

`SHA256SUMS` pins every sample and this README. The `test-vectors` feature
exposes the same bytes through `vectors::saved_output`. The tests in
`saved_output` and `tool_result_limit` read them.
