# Vendored fixtures

| file | source | commit | sha256 |
|---|---|---|---|
| log_format_golden.json | cortexkit/subconscious crates/subc-core/tests/fixtures/log_format_golden.json | 4bc4a8c595bb99d4e2d13aaef610100270898a82, then two ids replaced by invented ones in both copies | 6c9e933f83fb35283a277dedbb1ca10869794b5953dee0bf8702ac87ef0cc9df |

The authority side owns the fixture (the daemon repo defines the fleet log line format); re-vendor with the commit and digest updated whenever it changes.
