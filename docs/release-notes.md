# Release notes

## 20261210-223926 (5b1ff3b)

## Release Notes

This update introduces OpenSearch and OpenTelemetry support, standardizes licensing to Apache-2.0, and includes fixes for the `toon` and `throttle` packages.

### Added
*   **Connectors:** Added OpenSearch and OpenTelemetry connectors (`barn`).
*   **OpenTelemetry:** Implemented OpenTelemetry logs and metrics using only the standard library (`otlp`).
*   **Ingress:** Added PROXY protocol parsing, trusted-proxy evidence, and a hash-chained log.
*   **CI:** Configured fork pull requests to run real checks instead of skipping them.
*   **CI:** Added Go support for CodeQL and restored `toon` coverage to its 100% floor.
*   **Website:** Added consent-gated GA and a banner on the 404 page; added Runi favicons, footer, and developer guide.
*   **Branding:** Added the new Runi mascot (puppy digging up data cubes).

### Changed
*   **Licensing:** Relabeled remaining BSD-3-Clause and proprietary headers as Apache-2.0; replaced BSD-3-Clause with Apache-2.0 across the repository.
*   **CI:** Configured all jobs to run on the project's own runners with owner-only access.
*   **Documentation:** Corrected README content to match code and measured data; clarified that goggles and harness are in the artwork below; updated product name to "Runink TIDDE"; limited README adopters table to Runink; updated documentation book and fixed two pages.
*   **Toon:** Updated `v1.1.2` changelog.

### Fixed
*   **Throttle/Salvage:** Fixed `FuzzThrottle` for `NoJitter` and the fast path's null handling for custom decoders.
*   **Toon:** Ensured invalid JSON tag names follow `encoding/json` behavior on every toolchain; fixed decoding of quoted keys to unquoted text.

## 20261209-205449 (70076ee)

# Release Notes

This release introduces OpenSearch and OpenTelemetry support, updates the project's licensing to Apache-2.0, and includes various documentation, CI, and bug fixes.

### Added
*   **Connectors**: Added OpenSearch and OpenTelemetry connectors in the `barn` module.
*   **OTLP**: Added OpenTelemetry logs and metrics support using only the standard library in the `otlp` module.
*   **Ingress**: Added PROXY protocol parsing, trusted-proxy evidence, and a hash-chained log.
*   **CI**: Configured fork pull requests to run real checks instead of skipping them.
*   **CI**: Added Go support for CodeQL and restored `toon` coverage to its 100% floor.
*   **Website**: Added consent-gated Google Analytics (GA) and a banner on the 404 page.
*   **Website**: Added consent-gated GA, Runi favicons, footer updates, and a developer guide.
*   **Branding**: Added the new Runi mascot (puppy digging up data cubes).
*   **Docs**: Added the documentation book.

### Changed
*   **Licensing**: Relabeled BSD-3-Clause and proprietary headers as Apache-2.0 across the repository.
*   **CI**: Configured all jobs to run on the project's own runners with owner-only access.
*   **Docs**: Updated the README to correct inaccuracies and state only measured facts.
*   **Docs**: Clarified that the "goggles and harness" are in the artwork below, not above.
*   **Docs**: Updated documentation to reflect that the product is "Runink TIDDE".
*   **Docs**: Updated the README adopters table to list only Runink.
*   **Docs**: Updated `docs/release-notes.md` (curator updates).

### Fixed
*   **Throttle/Salvage**: Fixed `FuzzThrottle` for `NoJitter` and the fast path's null handling for custom decoders.
*   **Toon**: Fixed invalid JSON tag names

## 20261204-150822 (e58603e)

## Release Notes

This update introduces a TOML v1.0.0 reader, adds PROXY protocol support to ingress, and fixes several bugs in `barn`, `throttle`, and `toon`. It also includes CI improvements, documentation updates, and the new Runi mascot.

### Added
*   **TOML**: Added a TOML v1.0.0 reader and support for writing local date and time kinds as text.
*   **Ingress**: Added PROXY protocol parsing, trusted-proxy evidence, and a hash-chained log.
*   **Branding**: Added the new Runi mascot (puppy digging up data cubes).
*   **Website**: Added consent-gated GA, Runi favicons, footer, developer guide, and a consent-gated banner on the 404 page.

### Changed
*   **CI**: Configured fork pull requests to run real checks instead of skipping them.
*   **CI**: Enabled Go for CodeQL and restored `toon` coverage to its 100% floor.
*   **CI**: Configured all jobs to run on the project's own runners with owner-only access.
*   **Docs**: Updated documentation to reflect the product name "Runink TIDDE".
*   **Docs**: Updated the README adopters table to list only Runink.
*   **Docs**: Updated the documentation book and fixed two pages.
*   **Curator**: Updated `docs/release-notes.md`.

### Fixed
*   **Barn**: Fixed head detection to read the log forward instead of listing it.
*   **Barn**: Added test coverage for the `_checkpoint/` listing's skip of foreign names.
*   **Throttle/Salvage**: Fixed `FuzzThrottle` for `NoJitter` and the fast path's null handling for custom decoders.
*   **Toon**: Fixed invalid JSON tag names to follow `encoding/json` behavior on every toolchain (v1.1.2).
*   **Toon**: Fixed quoted keys to decode to their unquoted text.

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

