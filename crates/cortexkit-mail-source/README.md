# cortexkit-mail-source

Fail-closed matching for one message and one assigned address. The crate
takes already parsed message facts; it does not talk to mail providers, read
files, keep state, log, or decide who is authorized to see a message.

Use `Address::parse` for configuration, `Rule::from_json` for a rule, and
`RuleHistory::admits` for delivery decisions. `matches` checks just the message
facts and the rule, without any time check. Pass a trustworthy receipt instant
as `Received::at`, or an inclusive range as `Received::between` when the source
cannot prove an exact time. A message must match both its receipt-time rule and
the current rule, outside the activation ticks.

See [CONTRACT.md](CONTRACT.md) for parsing and matching rules. The optional
`test-vectors` feature exposes the [cross-language samples](test-vectors/mail-matching-v1/README.md)
and checksums as `vectors::CASES_JSON` and `vectors::SHA256SUMS`.
