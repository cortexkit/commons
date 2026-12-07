# Memory pack context v1

These are `context.session` requests and replies from Agents and Projects' samples,
captured from the real handler on a scratch store. `project-pack-unset` has a
project but no recorded pack; `project-pack-set-missing` has a record without
local archive bytes;
`project-pack-set-local` has the archive, and `project-pack-set-blocked` has the
same local archive plus a blocking registry status. `agent-part-via-persona`
shows an agent-role dependency pin beside its persona root and a project pack.
`no-project` is an assistant and has no `project_pack` member.

The `project-pack-v1.4` samples cover confirmed first-party publisher metadata
and a resolved dependency, a third-party pack with no dependencies, and a pack
with dependencies not yet resolved. Copy updated captures byte for byte and
refresh `SHA256SUMS` with `sha256sum *.json` in this directory.
