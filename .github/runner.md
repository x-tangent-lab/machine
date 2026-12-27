# CI Runner Configuration

Linux CI runs on GitHub-hosted `ubuntu-latest` executing [`scripts/ci.sh`](../scripts/ci.sh) (`--full` on pushes to `main` and release tags). macOS CI runs on GitHub-hosted `macos-latest` on pushes to `main` and release tags so macOS-specific process-group, signal, and shell execution paths and release binaries are verified on real macOS without slowing down pull-request turnaround.

## Security boundary

- Workflows pin all third-party GitHub Actions to full commit SHAs and declare minimal `permissions` (`contents: read` by default).
- Publishing uses keyless OIDC Trusted Publishing scoped to a protected GitHub Environment (`crates-io`) plus SLSA build provenance attestations on GitHub Release assets.
- This repository operates in **issues-only** mode (no external pull requests; see [`CONTRIBUTING.md`](../CONTRIBUTING.md)).

## Local verification

Any Linux (`x86_64`) developer machine with `rustup`, `bash`, `/bin/sh`, and `cargo-deny` can run the exact same verification script as CI:

```bash
./scripts/ci.sh          # standard pull-request suite
./scripts/ci.sh --full   # release and heavy stress suites
```
