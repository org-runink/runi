# Changelog

All notable changes to runi-avro are recorded here. This project follows Semantic Versioning.

## 0.1.0

- First public release.
- Minimum supported Rust version: 1.88 (checked with `cargo +1.88.0 check --all-targets`).
- The reader rejects a block whose record count understates its payload (trailing bytes) instead of silently dropping records.
- Known limitation, by format: no content integrity check for the null and deflate codecs (see README).
