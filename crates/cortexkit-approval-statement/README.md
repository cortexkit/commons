# cortexkit-approval-statement

What a person's device signs to approve something on a CortexKit computer, and the checks on it. Connected Devices and the CortexKit service both use this library, so there is one reading of a statement.

- `settings`: the answer to a card for changed settings.
- `presence`: the answer to "Verify it's you" on a paired device.
- `update`: one approval for the update plans of one or more paired computers.
- `ApprovalKey`: the two kinds of keys that can sign, P-256 and RSA-2048 (Windows Hello).

The caller says what it asked for and which key counts. The library reads no clock, no file and no network, and it never takes a key from an answer.

```rust
use cortexkit_approval_statement::settings::{verify_approval, Asked, Refusal, Signer};
use cortexkit_approval_statement::ApprovalKey;

fn approved(statement: &[u8], signature: &[u8], my_key_for: impl Fn(&Signer) -> Option<ApprovalKey>) -> bool {
    let asked = Asked {
        computer: "0101010101010101010101010101010101010101010101010101010101010101",
        plan_digest: "sha256:abababababababababababababababababababababababababababababababab",
        base_revision: "7",
        card: None,
        issued_ms: 1_700_000_000_000..=1_700_000_300_000,
    };
    verify_approval(statement, signature, &asked, |signer| Ok::<_, Refusal>(my_key_for(signer))).is_ok()
}
```

[CONTRACT.md](CONTRACT.md) has the exact forms and rules.
