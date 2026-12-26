# Changelog

## Unreleased

- `PostgresStore::migrate` refuses a chain with a version above `i32::MAX`
  (2147483647) before it runs any statement. Before, such a version was recorded
  as a negative number, and later runs tried to apply it again.
