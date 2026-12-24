# Doctor report vectors (v1)

`manifest.json` is canonical manifest JSON with one trailing LF. `inputs.json`
contains the fixed report context, the check and refused fix documents, and
the synthetic canaries. The context's two keys are for fixtures only.

For `report.json`, use the first key and supply the fixes in this order:
`store.note` times out; `store.backlog` returns `refused_fix`. Pass the tails
in order: empty, `tail-a.log`, `tail-b.log`, then `cr_tail` from `inputs.json`.
Tail A ends with LF and tail B ends without one. The CR-terminated line is
encoded in JSON so text checkout does not normalize it away.

`evicted-report.json` uses the same inputs and `evicted_body_bytes` as the
budget. The earliest line from tail A and the line from tail B have the same
timestamp. The first uses a path and the second a ref with the same first
HMAC window. The ref keeps its second window even after the path line is
evicted, and the drop on the evicted line still counts.

`timed-out-check.json` uses the same context and user text, but the check
times out and there are no fixes or tails. Expected reports are canonical
JSON without a trailing LF. `SHA256SUMS` pins every fixture's bytes.

`check-0.6.1.json` and `check-finding-extras.json` are the stdout of
`doctor check --json` for one finding, each with a trailing LF. The first was
written by a module built with `cortexkit-doctor` 0.6.1, before findings could
carry `detail`, `commands` and `setup_step`. The second is from the first version
that has them, for a caller that sets
`CORTEXKIT_DOCTOR_READS=finding-extras/v1`. Without that variable the newer
module must write exactly the first file. Every reader accepts the first; a
0.6.1 reader refuses the second with `shape`. Don't record the first again with
a newer version: it stands for the programs that are already installed.
