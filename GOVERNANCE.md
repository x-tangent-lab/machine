# Governance

## Maintainers and Decision Authority

`machine` is maintained by `x-tangent-lab`. Maintainers own language design, scope boundaries, IR schema stability, security response, and releases.

## Contribution Mode

`machine` operates in **`issues-only`** mode: source code is open and public issue reporting is welcome, while code changes are authored and merged exclusively by repository collaborators. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Licensing

All crates, standard library sources, conformance suites, and documentation in this repository are dual-licensed under **`MIT OR Apache-2.0`** ([LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)).

## Versioning and Deprecations

- `machine` follows [Semantic Versioning 2.0.0](https://semver.org/).
- While in `0.x`, breaking API or language changes may occur across minor releases (`0.x` → `0.(x+1)`) and are called out explicitly in [CHANGELOG.md](CHANGELOG.md).
- Incompatible changes to the `Flat`, `Position`, or `Saved` JSON wire formats increment `SCHEMA_VERSION` and are rejected cleanly on deserialization.
- Once `1.0.0` is released, breaking removals require at least one release carrying explicit deprecation warnings (`#[deprecated]`) and a migration note in [CHANGELOG.md](CHANGELOG.md).
- The supported Rust compiler floor (`rust-version`) is continuously verified in CI.
