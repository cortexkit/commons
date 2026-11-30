# Memory pack context v1

These are `context.session` requests and replies from the real handler on a
scratch store. `project-pack-unset` has a project but no recorded pack;
`project-pack-set-missing` has a record without local archive bytes;
`project-pack-set-local` has the archive, and `project-pack-set-blocked` has the
same local archive plus a blocking registry status. `agent-part-via-persona`
shows an agent-role dependency pin beside its persona root and a project pack.
`no-project` is an assistant and has no `project_pack` member.

Regenerate the JSON with
`ENTO_WRITE_SERVED_VECTORS=1 cargo test --workspace --locked -- memory_pack_v1_records_match_published_files`,
then refresh `SHA256SUMS` with `sha256sum *.json` in this directory.
