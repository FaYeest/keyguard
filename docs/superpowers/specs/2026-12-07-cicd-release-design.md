# KeyGuard CI/CD & Automated GitHub Releases Design

**Date:** 2026-12-07
**Status:** Approved
**Repository:** `https://github.com/FaYeest/keyguard`

## Intent & Why

Automate continuous integration (test, warning, build, and binary metadata verification) on every branch push, pull request, and merge to `main`, and automatically publish downloadable `keyguard.exe` release artifacts to GitHub Releases whenever `main` is updated after CI succeeds.

## Goals

- Automatically detect every branch push, PR targeting `main`, and merge/push to `main`.
- Run all unit tests (`cargo test --locked`), strict compiler warning gates (`-D warnings` on both `--lib` and `--bin keyguard`), and a standalone Windows x64 release build (`+crt-static`) with automated PE metadata verification (`WINDOWS_GUI`, `requireAdministrator`, `PerMonitorV2`, `RT_GROUP_ICON`).
- Publish verified binaries (`keyguard.exe`, versioned `.zip`, `SHA256SUMS.txt`) directly to GitHub Releases without rebuilding a second time:
  - When `Cargo.toml` version `v<version>` does not yet exist as a tag/release, create tag `v<version>` and publish a stable **Latest** GitHub Release.
  - When `v<version>` already exists (subsequent merges to `main` without a version bump), publish/update a rolling **`nightly`** pre-release without mutating existing stable releases.
- Expose CI status badge and GitHub Releases download links in `README.md` (EN & ID).

## Non-Goals & Anti-Goals

- **Non-goals:** Authenticode code signing (no EV certificate configured), multi-OS builds (KeyGuard is Windows-only), or running destructive `pnputil`/`osk`/`shutdown` commands in CI.
- **Anti-goals:** Publishing an unverified binary when CI fails, double-compiling Rust across separate CI and CD jobs, silently overwriting an immutable stable `v<version>` release, or failing CI due to `rustfmt`/`clippy` noise not present in local toolchain without verification.

## Constraints

- Target runner: `windows-latest` (`x86_64-pc-windows-msvc`), Rust `stable` (supporting `edition = "2024"`).
- Automated PE inspection script must be strictly read-only — `keyguard.exe` is **never executed** on the CI runner.
- `Cargo.toml` `version` is the single source of truth for stable release tags (`v<version>`).
- Permissions follow least privilege: workflow default `contents: read`; `cd-release` job requests `contents: write`.
- Concurrency cancels stale in-progress runs on feature branches/PRs (`cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}`), while never aborting an in-flight `main` release.

## Approaches Considered

1. **Single Chained Workflow (`.github/workflows/ci-cd.yml`) — Selected**
   - Two sequential jobs (`ci` → `cd-release` with `needs: [ci]`).
   - Reuses the exact binary artifact verified by `ci`, guarantees strict CI gating before release, and avoids `workflow_run` cross-workflow plumbing and duplicate builds.
2. **Two Separate Workflows (`ci.yml` + `release.yml` via `workflow_run`) — Rejected**
   - Clean sidebar separation, but requires extra cross-workflow artifact plumbing or double Rust compilation on every `main` merge.

## Architecture & Verification Details

1. **`.github/workflows/ci-cd.yml`**
   - Triggers: `push` (`branches: ['**']`), `pull_request` (`branches: ['main']`), `workflow_dispatch`.
   - **`ci` job (`windows-latest`):**
     - `actions/checkout@v4`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`.
     - Extract `VERSION` from `Cargo.toml`.
     - Run `cargo test --locked`.
     - Run `cargo rustc --lib -- -D warnings` and `cargo rustc --bin keyguard -- -D warnings`.
     - Build `cargo build --release --locked` with `RUSTFLAGS="-C target-feature=+crt-static"`.
     - Run `scripts/verify-release-binary.ps1` (read-only PowerShell audit checking file existence, non-zero size, PE subsystem `2` / `WINDOWS_GUI`, embedded `requireAdministrator`, `PerMonitorV2`, and `RT_GROUP_ICON` resource).
     - Package `dist/keyguard.exe`, `dist/keyguard-v<version>-windows-x64.zip`, and `dist/SHA256SUMS.txt` and upload via `actions/upload-artifact@v4`.
   - **`cd-release` job (`needs: [ci]`, `if: github.ref == 'refs/heads/main' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')`, `permissions: { contents: write }`):**
     - Download `keyguard-release` artifact from `ci`.
     - Check whether `git ls-remote --tags origin "refs/tags/v<version>"` already exists:
       - Missing → publish stable release `v<version>` (`--latest`, `--generate-notes`) using `gh release create` at `GITHUB_SHA`.
       - Exists → force-move/update `nightly` tag to `GITHUB_SHA` and create/replace pre-release `nightly` (`--prerelease`, commit summary in notes) with `--clobber` asset upload.
2. **`scripts/verify-release-binary.ps1`**
   - Reusable, standalone read-only PowerShell PE validator runnable both locally and in GitHub Actions (inspects DOS/PE headers, Subsystem field, embedded XML manifest strings, and RT_GROUP_ICON resource directory entry via pure .NET binary parsing — works identically on MSVC and GNU builds without requiring external `windres`!).
3. **`README.md`**
   - Add CI/CD status badge and concise EN & ID "Download" section linking directly to `https://github.com/FaYeest/keyguard/releases/latest`.
4. **Live End-to-End CI/CD Verification**
   - Push changes on branch `feat/cicd-github-releases`, open a PR targeting `main`, watch the live `ci` job turn green (confirming PR detection + `+crt-static` MSVC build + PE audit + 75/75 tests), then merge PR into `main` and watch `cd-release` publish `v0.1.0` to GitHub Releases.
