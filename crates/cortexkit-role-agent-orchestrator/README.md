# cortexkit-role-agent-orchestrator

> [!WARNING]
> **Alpha.** cortexkit-role-agent-orchestrator is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Wire contract for operations served by the CortexKit `agent-orchestrator/v1`
role: the module that runs agent sessions. Version 0.3.0 holds one operation
family, `awaited-work/v1`, through which a module that runs work for an agent
(a background command, a sidekick) registers that work on the agent's session
and reports its result, so the orchestrator can deliver it and hold a worker
open until it arrives. Open and progress calls may name the approval card the
work waits on (`card_id`); an implementer that accepts it lists
`awaited-work-card/v1`.

`CONTRACT.md` is normative. The crate has serde types, bounds checks and
packaged test vectors (feature `test-vectors`); it has no transport, store or
runtime.
