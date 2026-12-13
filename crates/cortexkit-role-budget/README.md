# cortexkit-role-budget

> [!WARNING]
> **Alpha.** This crate is in early development. Pin an exact version if you
> depend on it.

`budget/v1` wire types and pure request validation for spend limits. This
crate does not place holds, track spending, or decide whether work may spend.
See [CONTRACT.md](CONTRACT.md) for what budget owners and spenders must do.
Owners advertising `budget-media/v1` can also evaluate media spend against
media rules. These rules and their card verdicts are separate from ordinary
spend limits.

```rust
use cortexkit_role_budget::{validate_verdict_request, Kind};
use serde_json::json;

let request = validate_verdict_request(&json!({
    "request_id": "example-run-42",
    "kind": "model",
    "est_cost_nanos": 1_000_000
}))?;
assert_eq!(request.kind, Kind::Model);
# Ok::<(), cortexkit_role_budget::ValidationError>(())
```

The portable samples and their SHA-256 manifest are in
[test-vectors/budget-v1](test-vectors/budget-v1/README.md).
