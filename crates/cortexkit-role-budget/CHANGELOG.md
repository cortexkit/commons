# Changelog

## 0.1.1

- Keep unknown `Scope` and `Period` wire values as an unknown value instead
  of failing the whole reply, so a later budget release can add values
  without requiring readers to update first.

## 0.1.0

- Publish the `budget/v1` verdict and release wire types, spend-limit refusal
  detail, pure verdict request validation, and portable test vectors.
