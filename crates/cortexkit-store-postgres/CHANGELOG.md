# Changelog

## 0.2.1

- `PostgresStore::migrate` refuses a chain with a version above `i32::MAX`
  (2147483647) before it runs any statement. Before, such a version was recorded
  as a negative number, and later runs tried to apply it again.
- `PostgresStore::migrate` also refuses a namespace that already has such a
  negative version recorded, and names it in the error, before it applies
  anything. Before, the number was overlooked and migrations could run twice, or
  taken for a very high version and none ran. To go on, give that
  migration a lower number, in its chain and in `cortexkit_schema_version`.
