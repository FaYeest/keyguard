# KeyGuard CI/CD & Automated GitHub Releases Implementation Plan

> **For agentic workers:** Execute tasks cleanly in order, verifying every step locally and then live on GitHub Actions (`windows-latest`) via Pull Request before merging to `main`.

**Goal:** Add a unified GitHub Actions CI/CD pipeline (`.github/workflows/ci-cd.yml`) that validates every branch push, Pull Request, and merge to `main`, verifies the standalone Windows PE binary read-only, and automatically publishes `keyguard.exe`, a versioned `.zip`, and `SHA256SUMS.txt` to GitHub Releases (`v<version>` stable on first publish, `nightly` pre-release on subsequent merges without a version bump).

**Architecture:** Single chained workflow (`ci` → `cd-release`) running on `windows-latest` (`x86_64-pc-windows-msvc` with target-scoped `+crt-static`), paired with a reusable read-only PE audit script (`scripts/verify-release-binary.ps1`) and updated bilingual download/badge docs in `README.md`.

**Tech Stack:** GitHub Actions (`actions/checkout@v4`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`, `actions/upload-artifact@v4`, `actions/download-artifact@v4`), PowerShell (`pwsh` / 5.1-compatible), GitHub CLI (`gh`), Rust Cargo (`x86_64-pc-windows-msvc`).

**Binding Spec:** `docs/superpowers/specs/2026-12-07-cicd-release-design.md`

---

### Task 1: Create Read-Only PE Release Verification Script (`scripts/verify-release-binary.ps1`)

**Files:**
- Create: `scripts/verify-release-binary.ps1`

**Requirements:**
- Strictly read-only (reads bytes via `[System.IO.File]::ReadAllBytes`, never executes the binary).
- Parameters:
  - `[Parameter(Mandatory = $true)] [string]$Path`
  - `[switch]$RequireStaticCrt` (when set on MSVC CI builds, parses the PE Import Table and fails if `VCRUNTIME140*.dll` or `MSVCP140*.dll` is imported).
- Checks performed:
  1. File exists and size > 0 bytes.
  2. DOS header (`MZ`) and PE signature (`PE\0\0`).
  3. PE32+ (`0x20B`) 64-bit optional header and `Subsystem == 2` (`IMAGE_SUBSYSTEM_WINDOWS_GUI`).
  4. Section table RVA-to-file-offset helper, parsing Resource Directory (`DataDirectory[2]`) root entries to confirm:
     - `RT_ICON` (ID `3`)
     - `RT_GROUP_ICON` (ID `14`)
     - `RT_VERSION` (ID `16`)
     - `RT_MANIFEST` (ID `24`)
  5. Traverses the `RT_MANIFEST` (ID `24`) tree to extract the embedded manifest XML payload and asserts it contains both `requireAdministrator` and `PerMonitorV2`.
  6. When `-RequireStaticCrt` is specified, parses the Import Directory (`DataDirectory[1]`) DLL names and fails if any `vcruntime*.dll` or `msvcp*.dll` dynamic MSVC runtime DLL is present.
- Prints a clean structured summary (file size, SHA-256, subsystem, resource IDs, manifest checks, imported DLL count) and exits `0` on pass, non-zero with descriptive error on any violation.

**Verification:**
1. Run against existing local `target\release\keyguard.exe` → exits `0` and confirms `WINDOWS_GUI`, `RT_ICON`, `RT_GROUP_ICON`, `RT_VERSION`, `RT_MANIFEST`, `requireAdministrator`, `PerMonitorV2`.
2. Negative test: run against a temporary non-PE file in `C:\Users\Farras\AppData\Local\Temp\antigravity` → exits non-zero with clear error, then delete temporary file.

---

### Task 2: Add `.github/workflows/ci-cd.yml` and Update `README.md`

**Files:**
- Create: `.github/workflows/ci-cd.yml`
- Modify: `README.md`

**Requirements for `.github/workflows/ci-cd.yml`:**
- `name: KeyGuard CI/CD`
- `on`:
  - `push`: `branches: ['**']`
  - `pull_request`: `branches: ['main']`
  - `workflow_dispatch`: `{}`
- Top-level `permissions: { contents: read }` (least privilege).
- `concurrency`:
  - `group: ${{ github.workflow }}-${{ github.ref }}`
  - `cancel-in-progress: ${{ github.ref != 'refs/heads/main' }}`
- `defaults.run.shell: pwsh`
- **Job 1: `ci` (`runs-on: windows-latest`)**
  1. `actions/checkout@v4`
  2. `dtolnay/rust-toolchain@stable` with `targets: x86_64-pc-windows-msvc`
  3. `Swatinem/rust-cache@v2`
  4. Extract crate version from `Cargo.toml` (`version` under `[package]`) and export as step output (`version`).
  5. Run `cargo test --locked` (unit tests only; safe & non-destructive).
  6. Run strict warning checks:
     - `cargo rustc --lib -- -D warnings`
     - `cargo rustc --bin keyguard -- -D warnings`
  7. Build standalone release executable:
     - Env: `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS: "-C target-feature=+crt-static"`
     - Command: `cargo build --release --locked --target x86_64-pc-windows-msvc`
  8. Audit binary read-only:
     - `.\scripts\verify-release-binary.ps1 -Path target\x86_64-pc-windows-msvc\release\keyguard.exe -RequireStaticCrt`
  9. Package release artifacts into `dist/`:
     - Copy `keyguard.exe` → `dist/keyguard.exe`
     - Create `dist/keyguard-v<version>-windows-x64.zip` containing `keyguard.exe` and `README.md`
     - Generate `dist/SHA256SUMS.txt` (lowercase hex + two spaces + filename, Unix LF, standard `sha256sum` format) for `keyguard.exe` and `keyguard-v<version>-windows-x64.zip`
  10. Upload `dist/` via `actions/upload-artifact@v4` (`name: keyguard-dist`, `retention-days: 14`, `if-no-files-found: error`).
  11. Expose `outputs.version` from the job for `cd-release`.
- **Job 2: `cd-release` (`needs: [ci]`, `runs-on: windows-latest`)**
  - `if: github.ref == 'refs/heads/main' && (github.event_name == 'push' || github.event_name == 'workflow_dispatch')`
  - `permissions: { contents: write }`
  - Steps:
    1. `actions/checkout@v4` with `fetch-depth: 0`
    2. `actions/download-artifact@v4` (`name: keyguard-dist`, `path: dist`)
    3. Publish GitHub Release using `gh` (`GH_TOKEN: ${{ secrets.GITHUB_TOKEN }}`):
       - Stable tag `v<version>`:
         - Check `gh release view "v<version>"` and remote tag `refs/tags/v<version>`:
           - If release `v<version>` does **not** exist: create stable Latest release `v<version>` with `dist/keyguard.exe`, `dist/keyguard-v<version>-windows-x64.zip`, `dist/SHA256SUMS.txt`, `--target "$env:GITHUB_SHA"`, `--title "KeyGuard v<version>"`, `--latest`, `--notes` (bilingual quick install + SHA-256 summary), `--generate-notes`.
           - If release `v<version>` **already** exists: prepare `dist/keyguard-nightly-windows-x64.zip` + matching `dist/SHA256SUMS.txt`, create or update pre-release `nightly` pointing to `$env:GITHUB_SHA` (`--prerelease`, `--latest=false`, `--clobber` upload), never touching stable `v<version>`.

**Requirements for `README.md`:**
- Add CI/CD status badge (`https://github.com/FaYeest/keyguard/actions/workflows/ci-cd.yml/badge.svg`) and Latest Release badge (`https://img.shields.io/github/v/release/FaYeest/keyguard`) at the top.
- Add concise **Download (Prebuilt Binary)** / **Unduh (Executable Siap Pakai)** sections linking directly to `https://github.com/FaYeest/keyguard/releases/latest` with SHA-256 verification example (`Get-FileHash keyguard.exe -Algorithm SHA256`).

---

### Task 3: End-to-End Live Verification on GitHub Actions (Branch → PR → Merge → GitHub Release)

1. Create feature branch `feat/cicd-github-releases` from `main`.
2. Commit `docs/superpowers/specs/2026-12-07-cicd-release-design.md`, `docs/superpowers/plans/2026-12-07-cicd-github-releases.md`, `scripts/verify-release-binary.ps1`, `.github/workflows/ci-cd.yml`, and `README.md`.
3. Run local `cargo test` + `scripts/verify-release-binary.ps1` before pushing.
4. Push `feat/cicd-github-releases` and open a Pull Request into `main` using `gh pr create`.
5. Wait for and inspect the live `ci` job run on GitHub Actions (`gh run watch` / `gh pr checks`) — verify tests, `-D warnings`, MSVC `+crt-static` build, PE audit (`-RequireStaticCrt`), and artifact packaging all pass green (fixing any live runner issue on the PR branch before merge).
6. Merge the PR into `main` (`gh pr merge --merge --delete-branch`), pull local `main`, and watch the live `push` to `main` run execute `ci` → `cd-release`.
7. Verify `gh release view v0.1.0` shows all 3 downloadable assets (`keyguard.exe`, `keyguard-v0.1.0-windows-x64.zip`, `SHA256SUMS.txt`) live on `https://github.com/FaYeest/keyguard/releases/tag/v0.1.0`.
