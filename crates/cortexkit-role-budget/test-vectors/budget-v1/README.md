# budget/v1 test vectors

Each JSON file is a method params object, a reply body, or an ERROR body,
without a transport envelope. Ids are invented. The files are compact JSON
with one final newline; `SHA256SUMS` pins their exact bytes.

| File | Meaning |
| --- | --- |
| `verdict-request.json` | `budget.verdict` with all attribution and hold members |
| `verdict-extension-request.json` | `budget.verdict` extending a hold under a new request id |
| `verdict-allow-with-hold.json` | Permission with a hold id and expiry |
| `verdict-allow.json` | Permission with no recorded hold |
| `verdict-refuse.json` | The request would cross a limit |
| `verdict-pending.json` | A card is open; do not spend yet |
| `release-request.json` | `budget.release` for a hold |
| `release-released.json` | The hold was released |
| `release-unknown.json` | The owner did not know the hold |
| `refusal-spend-limit-reached.json` | A spender's refusal with a limit and open card |
| `refusal-malformed.json` | The owner's refusal naming a malformed request member |
| `refusal-not-permitted.json` | The owner's refusal of a caller that is not admitted |
