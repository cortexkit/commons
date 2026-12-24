# Changelog

## 0.1.5

- The wire vectors describe Claude Code 2.1.358: new version strings, the header
  `x-claude-1p-request-class`, the beta `tool-provenance-2026-10-26`, and two betas
  in another place. The seven cases, their inputs and the shape of the file stay the
  same, and no Rust code changes.

## 0.1.4

- Add `anthropic_credit_balance_exhausted_exact` and the observed
  `ANTHROPIC_CREDIT_BALANCE_MESSAGE` for blocking account observations that stop
  routing to the account, requiring HTTP 400, `invalid_request_error`, and the
  entire case-sensitive message.
  Keep `anthropic_credit_balance_too_low` unchanged as a loose substring hint
  for logging or display, and clarify the fixture message's provenance.

## 0.1.3

- Correct the Claude Code 2.1.302 wire vectors' beta lists to match an
  interactive 2.1.302 capture for every model and request class: the
  mid-conversation-system, mid-conversation-output-config, advisor-tool and
  fallback-credit betas are removed, thinking-binding-controls and
  thinking-display-updates are on every main list, and selection follows the
  request class. The same seven cases, placeholder credentials. The one known
  difference from Claude Code (the body's thinking display value) is described
  in the vectors README. No runtime behaviour changes.

## 0.1.2

- Replace the Claude OAuth wire test vectors with the set for the Claude Code
  2.1.302 identity: `cc_version` 2.1.302.*, the new billing fields
  `cc_turn_origin`, `cc_prompt_index` and `cc_turn_index`, the
  `x-claude-code-request-class` and `x-claude-code-prompt-id` headers, and the
  updated beta lists. The same seven cases, uncompressed bodies only, with
  placeholder credentials. A client still on the 2.1.280 identity pins 0.1.1.
  No runtime behaviour changes.

## 0.1.1

- Ship the Claude OAuth wire test vectors inside the package under
  `test-vectors/claude-oauth-wire/`, exposed through the `vectors` module
  behind the new `test-vectors` feature. Each case fixes a host request and
  the exact headers, body, billing header and `cch` a client must send on the
  OAuth route, so every client that sends Claude Code-shaped requests tests
  against the same bytes. No runtime behaviour changes.

## 0.1.0

- Initial public release of Anthropic authentication-header policy, stable beta
  merging and removal, account-limit and out-of-credit classifiers, and the
  unified quota-header allowlist.
