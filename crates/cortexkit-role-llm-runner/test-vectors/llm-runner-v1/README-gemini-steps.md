# Gemini agent step display vectors

`display-gemini-steps.json` pins the body and expected display row for each
of four consecutive steps from a `session.read` recording made with Google's
Antigravity agent 1.5.29 on Linux. The capture ran against a loopback mock
provider with invented content. Only the step bodies are included. The
recorded tool name was replaced with the neutral `mcp_sample_echo` in the
stored bodies and expected row; all other body values, including generated
ids, times, and digests, are as recorded.

Cases marked `synthetic` are constructed. They cover error and structured
tool responses, a checkpoint, an other step, a tool step with no parts, an
inline file, reasoning, unrecognized parts and step kinds, malformed `parts`,
and an argument limit that falls inside a UTF-8 character. `SHA256SUMS` pins
the vector and this provenance note.
