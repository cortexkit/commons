# cortexkit-session-description

> [!WARNING]
> **Alpha.** cortexkit-session-description is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Transport-free serde types and packaged vectors for `session-description/v1`.
A module that starts sessions serves one read, `session.describe`. It says what
a live session is: its role, its agent, its project, the runner it runs on and
the step transforms in its plan. The answer is for display and for choosing a
rule, never proof of who is calling.

The [contract](CONTRACT.md) is normative. `request` holds the request,
`description` the answer and `errors` the refusals. Enable `test-vectors` for
the bundled [vectors](test-vectors/session-description-v1/README.md).

```rust
use cortexkit_session_description::{role_kind, DescribeRequest, Refusal, Role, Scope, SessionDescription};

let request = DescribeRequest::new(Scope::new("scope-one", 1)).with_plan_id("5e3b81ac");
let description = SessionDescription::new()
    .with_plan_id("5e3b81ac")
    .with_role(Role::new().with_kind(role_kind::WORKER).with_read_only(false));
assert_eq!(description.plan_id, request.plan_id);
assert!(description.project.is_none()); // the owner doesn't know it
assert!(Refusal::not_ready(500).is_retryable());
```

No transport, store or module lookup is provided here.
