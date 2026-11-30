# Release notes

## 20261130-190858 (65b643e)

## Release Notes

This update introduces a TOML v1.0.0 reader, adds PROXY protocol support to the ingress, and refines the `toon` decoder for JSON compatibility. It also includes significant CI/CD pipeline hardening, documentation updates, and bug fixes for `barn` and `throttle`.

### Added
*   **TOML Reader**: Implemented a TOML v1.0.0 reader; local date and time kinds are now written as text.
*   **Ingress**: Added PROXY protocol parsing, trusted-proxy evidence, and a hash-chained log.
*   **Website**: Added consent-gated Google Analytics (GA) and a banner to the 404 page; added Runi favicons, footer, and developer guide.

### Changed
*   **CI/CD**:
    *   Fork pull requests now run the real checks instead of skipping them.
    *   All jobs run on the project's own runners with owner-only access.
    *   Configured Go for CodeQL and restored `toon` coverage to its 100% floor.
*   **Documentation**:
    *   Updated product name to "Runink TIDDE".
    *   README adopters table now lists only Runink.
    *   Updated the documentation book and fixed two pages.
    *   Updated `docs/release-notes.md`.
*   **API/Consumers**: Adjusted `runi` to fit two real consumers before the API freeze.
*   **Changelog**: Added v1.0.0 changelog.

### Fixed
*   **`toon`**:
    *   Invalid JSON tag names now follow `encoding/json` behavior on every toolchain.
    *   Quoted keys now decode to their unquoted text.
*   **`barn`**:
    *   Head detection now reads the log forward instead of listing it.
    *   Added test coverage for `_checkpoint/` listing skipping foreign names.
*   **`throttle`/`salvage`**: Fixed `FuzzThrottle` for `NoJitter` and the fast path's null handling for custom decoders.

## 20261114-132942 (b350063)

## Release Notes

This release introduces a TOML v1.0.0 reader, updates `toon` serialization behavior for tags and indentation, fixes `barn` head detection, and restricts CI jobs to project-owned runners.

### Added
* **TOML**: Implemented a TOML v1.0.0 reader.
* **TOML**: Added support for writing local date and time kinds as text.
* **Toon**: Added support for honoring a `toon` tag when a `json` tag is absent.
* **Toon**: Expanded indentation acceptance to allow any consistent indent unit, not just two spaces.
* **Runi**: Adapted `runi` to fit two real consumers prior to API freeze.

### Changed
* **CI**: Configured all jobs to run exclusively on the project's own runners with owner-only access.
* **Barn**: Changed head detection to read the log forward instead of listing the directory.
* **Toon**: Removed "odd indent" from the second refusal list.
* **Docs**: Recorded two `toon` behavior changes in the v1.0.0 changelog.

### Fixed
* **Barn**: Fixed an issue where the head was found by listing the directory, which could be unreliable.
* **Toon**: Fixed a test that incorrectly read its own earlier result and restored a missing coverage case.
* **Toon**: Fixed the root-array assertion in the indent test.
* **Toon**: Ensured level skips are still refused once a unit is established (added coverage).
* **Barn**: Added coverage for `_checkpoint/` listing to ensure foreign names are skipped.

