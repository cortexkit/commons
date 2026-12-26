# Changelog

## 0.20.0

- `ProviderUsage` gains `label`, omitted when unset: the word that the person
  chose when they stored the credential, for telling two of one provider apart.
  For display only.
- `ProviderUsage` gains `same_key`, serialized as `sameKey` and omitted when
  unset: the same on every computer that holds the same stored credential. Two
  entries from different computers with an equal `sameKey` are one key.
  Different or absent ids say nothing, and neither do equal labels.
- `ProviderUsage` gains `causes`, omitted when unset: what went wrong, as codes
  with named values (`cortexkit-causes`), on an entry without figures or with old
  ones. A malformed cause is passed over and never fails the entry. `error_class`
  and `error` keep their meaning.
- Minor bump: `ProviderUsage` gains public fields, so code that builds it with a
  struct literal has to name them.

## 0.19.0

- `Usage` gains `unmetered_pools`, serialized as `unmeteredPools` and omitted
  when unset: pools the account has but the provider doesn't measure, each with
  an `id`, optional `title` and `model_scope`, and a `charge` (`included` or
  `pay_as_you_go`; open vocabulary, where an unknown value is read as costing
  money). A listed pool is neither 0% nor 100% used.

## 0.18.0

- `ProviderUsage` gains `person_id`, serialized as `personId` and omitted when
  unset: the person within `account` an entry describes, for providers where
  one account (a shared workspace) holds several people with their own
  allowances. Two entries with the same `provider` and `account` and different
  `person_id` are different allowances. Absence means the person isn't known,
  never "the same person as another entry".

## 0.17.0

- `RateWindow` gains `model_scope`, serialized as `modelScope` and omitted when
  unset: which of the account's models draw on the window, as far as the
  upstream says. `all` means every model counts against it; `subset` means
  only some do and the reading doesn't list them, so the window's identifier
  and title are the only names for that group. Absence means the producer
  didn't say, never `all`.
- New `model_scope` vocabulary: `all`, `subset`. The list is open: an unknown
  value decodes intact, and a consumer must handle it.
- Minor bump: `RateWindow` gains a public field, so code that builds it with a
  struct literal must add `model_scope`. A body from before this release still
  decodes.

## 0.16.0

- `SavedResets` gains `kinds`: the same saved resets grouped by what a reset
  restores, each with a count and soonest expiry (`SavedResetKind`). It is
  serialized as `kinds` and omitted when empty, which means the upstream states
  no kind. When present, the counts add up to `availableCount`.
- New `saved_reset_kind` vocabulary: `session`, `weekly`, `full`,
  `model_weekly`. The list is open: an unknown kind decodes intact, and a
  consumer must render it.
- Minor bump: `SavedResets` gains a public field, so code that builds it with a
  struct literal must add `kinds`. A body from before this release still
  decodes.
