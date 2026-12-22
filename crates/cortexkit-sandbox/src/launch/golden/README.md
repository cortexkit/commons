These reference profiles were captured from the pre-extraction renderers. They
cover the caller bypass (no rules), a read-deny profile that also denies writes
to the same paths, an ordinary deny-list profile, and an allow-list profile.
Bypass is not a profile accepted by the launcher.

- Seatbelt records the rendered profile text.
- Bubblewrap records the NUL-delimited mount arguments as one argument per
  line. The temporary root is rewritten to `/fixture`, its host ancestor
  guards are omitted, and the mask-data descriptor number is replaced by
  `<data-fd>`.
- Landlock records the final `PathBeneath` access masks and the signal scope
  request in isolated processes, for both direct launch and bubblewrap
  re-entry. Direct deny-list cases omit mount-only controls; native acceptance
  tests separately exercise splitting grants around actual denies.

`bubblewrap-app-launch.golden` isn't one of those captures. It records the mounts
of the `deny_app_launch` rule, one operation per line, for a runtime directory in
`/fixture/users/7`.
