# Reasoning payloads in move packages

- `package.jsonl` shows which provider bytes each reasoning part carries after one standard base64 decode of `signature.data`; all payloads and model ids are made up.
- `SHA256SUMS` pins this README and the package by SHA-256.

| Part id | Text after one decode |
| --- | --- |
| `anthropic-thinking` | `ZmljdHVyZS1zaWduYXR1cmU=` |
| `anthropic-redacted` | `cmVkYWN0ZWQtZmljdHVyZQ==` |
| `gemini-thought` | `dGhvdWdodC1maXh0dXJl` |
| `openai-item` | `{"type":"reasoning", "id":"rs_fixture_single", "summary":[{"type":"summary_text","text":"Compare the colors."}], "encrypted_content":"fixture-encrypted-single"}` |
| `openai-split-first` | `{"type":"reasoning", "id":"rs_fixture_split", "summary":[{"type":"summary_text","text":"Start with red."},{"type":"summary_text","text":"Compare with blue."}], "encrypted_content":"fixture-encrypted-latest"}` |
| `openrouter-details` | `[{"type":"reasoning.encrypted", "data":"fixture-router-details", "index":0}]` |

The fourth package entry holds the two parts of one OpenAI item. `openai-split-first` carries both summaries and the newest encrypted content. `openai-split-second` retains its display summary and carries no signature.
