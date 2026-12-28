# CI Runner Configuration

Linux CI runs on GitHub-hosted `ubuntu-latest` using a pinned, SHA-256-verified public `cimple` release binary ([`.github/actions/install-cimple/action.yml`](actions/install-cimple/action.yml)) to execute [`ci.cimple`](../ci.cimple) (`--base <pull_request.base.sha>` with `fetch-depth: 2` on pull requests, and `--everything` on pushes to `main` and release tags). macOS CI runs on GitHub-hosted `macos-latest` on pushes to `main` and release tags so macOS-specific process-group, signal, and shell execution paths and release binaries are verified on real macOS without slowing down pull-request turnaround.

## Security boundary

- Workflows pin all third-party GitHub Actions to full commit SHAs, verify the downloaded `cimple` binary against an exact pinned SHA-256 checksum, and declare minimal `permissions` (`contents: read` by default).
- Publishing uses keyless OIDC Trusted Publishing scoped to a protected GitHub Environment (`crates-io`) plus SLSA build provenance attestations on GitHub Release assets.
- This repository operates in **issues-only** mode (no external pull requests; see [`CONTRIBUTING.md`](../CONTRIBUTING.md)).

## Local verification

Any Linux (`x86_64`) developer machine with `cimple`, `rustup`, `git`, `/bin/sh`, `python3`, and `cargo-deny` can run the exact same pipeline as CI:

```bash
cimple run -c ci.cimple --base origin/main  # selective pull-request suite
cimple run -c ci.cimple --everything        # full suite including release, stress, and benchmarks
```
