# `session-description/v1`

A module that starts sessions answers one read, `session.describe`: what a
live session is, and what its plan says about it. The answer is **for display
and for choosing a rule, never proof of who is calling**. That proof stays the
service's stamp on the route, and nothing in the answer replaces, extends or
confirms it. Never grant a right because of it: a rule chosen by it may
refuse, or not apply.

Normative wire contract, crate version **0.1.0**. Every **[pinned]** item is a
binding requirement. The crate supplies serde types, refusal classification
and packaged vectors. It has no transport and no store.

The *owner* is the module that started the session. The *reader* is whoever
asks.

## 1. Capability and request

- [pinned] An owner lists `session-description/v1` (`PROVIDES`) in its
  manifest's `capabilities.provides` and serves `session.describe`.
- [pinned] The reader asks the owner that the stamp on its route names. The
  scope's `ref` and `epoch` come from the same stamp.
- [pinned] The request is `{scope: {ref, epoch}, plan_id?}`
  (`DescribeRequest`). `ref` and `plan_id` are strings, `epoch` is an unsigned
  64-bit integer. The request is closed: an unknown member, a missing one or a
  wrong type is `invalid_params`.
- [pinned] `plan_id` is a plan's identity as `llm-runner/v1` defines it
  (§10.1). `step-transform-provider/v2` carries it on a hook call as `plan_id`.
  An owner compares it and never guesses a near one.

## 2. Who may ask

- [pinned] A module or program on this computer, over a route without a
  scope, may ask about every live scope whose `ref` it names. Knowing the
  `ref` is enough: it is random, and the service shows it only on routes
  opened under that scope, so whoever knows it serves that session.
- [pinned] A paired computer, an app and an agent's own scoped route may not
  ask. They get `scope_unknown`, with the same message and without a detail,
  exactly as for a `ref` that never existed (`Refusal::scope_unknown`). They
  get no refusal of their own, so nobody can test from there which refs exist.
- [pinned] For the same reason the owner checks in this order, and the first
  check that fails answers: the form of the request (`invalid_params`), the
  caller (`scope_unknown`), whether the owner is ready (`not_ready`), the scope
  (`scope_unknown`), its epoch (`scope_epoch_stale`), the plan
  (`plan_unknown`).

## 3. The answer

```json
{
  "plan_id": "1111111111111111111111111111111111111111111111111111111111111111",
  "role": {"kind": "worker", "contract": "example/worker.code@1", "package": null, "package_version": null, "read_only": false},
  "agent": {"agent_id": "agent-one", "name": "Willow"},
  "project": {"project_id": "project-one", "name": "Garden planner"},
  "session": {"runner": "example-runner", "harness": "example-harness", "session": "session-one"},
  "program": null,
  "step_transforms": [
    {"provider": "command-check",
     "subscriptions": [{"hook": "pre_tool", "phase": "validate", "tools": ["bash"], "on_unavailable": "refuse"}]}
  ]
}
```

- [pinned] **Always present.** Every member shown above is always present, also
  inside the objects. What the owner doesn't know is `null`, never left out, so
  a strict reader can refuse on `null`. An answer without one of these members
  is malformed. `null` for a whole object means that the owner knows none of
  its members.
- [pinned] **Unknown members.** New members may be added. A reader ignores a
  member that it doesn't know, and reads a later member that an older owner
  leaves out as `null`.
- [pinned] `plan_id` is the plan that this answer describes. When the request
  names one, it is that one.
- [pinned] `role.kind` is an open string: `head` is the agent's own session,
  `worker` one that works on a task for an agent (`role_kind`). A reader keeps
  a kind that it doesn't know and doesn't treat it as one of these two.
- [pinned] `role.contract` is the kind of work, `role.package` is who does it.
  A built-in role and a package that replaces it have the same `contract`.
  `package` is `null` for a built-in role as well as when the owner doesn't
  know; a rule that covers a kind of work therefore looks at `contract`.
  `package` is the name without the version, which stands in
  `package_version`, so a rule about a package holds over its updates.
- [pinned] `role.read_only` is read from the plan's tools: true when none of
  them runs commands or changes files.
- [pinned] `agent` is the agent itself, or the one a worker works for. It is
  attribution only, never authority.
- [pinned] `session` says where the session runs, with the owner's names. A
  runner may bind its routes to a provider with names of its own, so a reader
  doesn't look for these on a route. To join a program's conversation to that
  of its session, it compares scopes: the stamp on the program's route names
  the parent scope, and the runner's route to the provider stands under that
  scope.
- [pinned] `program` is `{run_id}` when the scope is a code program's run, and
  otherwise `null`. All other members then describe the session that started
  the program.
- [pinned] `step_transforms` lists the plan's step-transform items and their
  subscriptions in plan order. It is `null` when the owner doesn't know them,
  and `[]` when the plan has none. In a subscription `phase` is `null` on a
  hook without phases, and `tools` is `null` when the plan names no tools,
  which on a tool hook means every tool. `hook`, `phase` and `on_unavailable`
  are open strings with the spellings of `step-transform-provider/v2`.

## 4. Never in the answer

- [pinned] No prompts, no persona text, no `params` and no credentials. An
  item's `preset` and `params` are between the plan and that provider.
- [pinned] No member holds free-form JSON, and none may be added that does.
  The types have none, so an owner that builds its answer with them can't pass
  such content on in a member of its own, and a reader that decodes with them
  drops it. Every string is an id, an open name or a display name.

## 5. Constant

- [pinned] For one `(ref, epoch, plan_id)` the answer doesn't change, the names
  of agent and project excepted: these are for display. A reader asks once and
  keeps the answer while the scope lives. That includes `null`: an owner that
  will know a member in a moment answers `not_ready` instead of `null` now and
  a value later. `SessionDescription::same_apart_from_names` compares two
  answers in this way.
- [pinned] **An owner keeps what it needs to describe a plan for as long as a
  run under that plan can live,** also after a newer plan was applied and after
  its own restart. A run that waits for a person can live for days.
  `plan_unknown` in that time would make a strict reader refuse every call of
  the run.
- [pinned] **Without `plan_id`** the answer describes the plan that the owner
  knows to be applied. That can be behind or ahead of a call that is under way,
  and it changes with the plan. A reader keeps such an answer only under the
  `plan_id` it carries. A reader that decides by the role sends the id of the
  call it decides on.

## 6. Refusals

A refusal is `{code, message, detail?}` (`Refusal`). `message` is for people.

| Code | When | Detail | Retry |
|---|---|---|---|
| `invalid_params` | the request is malformed | `field?` | no |
| `scope_unknown` | the scope isn't the owner's or has ended, or this caller may not ask (§2) | none | no |
| `scope_epoch_stale` | the scope lives, but has another epoch than the one asked for | none | no |
| `plan_unknown` | the plan isn't one of this session, or is no longer kept | none | no |
| `not_ready` | the owner is still starting | `retry_after_ms` | yes |

- [pinned] Only `not_ready` is retryable; `retry_after_ms` is the wait in
  milliseconds. All others are terminal for the unchanged request.
- [pinned] Codes are open strings. A reader keeps a code that it doesn't know
  and treats it as terminal (`errors::is_terminal`).

## 7. Vectors

`test-vectors/session-description-v1/` ships in the package, and the feature
`test-vectors` gives the `vectors` module with the same bytes. They cover the
request, the answer with every member, answers that a reader must refuse or
must read leniently, who may ask, constancy and the refusals.
