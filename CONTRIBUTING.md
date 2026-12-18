# Contributing to Meld-rs

Thank you for your interest in improving Meld-rs! Contributions of all kinds
are welcome: bug reports, documentation fixes, translations, tests, and code.

By participating in this project you agree to keep discussions constructive and
respectful.

## Reporting bugs and requesting features

Open an issue on [GitHub](https://github.com/brandochn/meld-rs/issues) and
include:

- A clear description of the problem or feature request
- Steps to reproduce the issue
- Expected and actual behaviour
- Your operating system, Rust version, and Meld-rs version
- Relevant log output from `meld-rs.log` (written next to the executable or in
  the system temp directory)

For small fixes you can open a pull request directly. For larger changes,
consider opening an issue first so we can agree on the approach.

## Development setup

Make sure the build dependencies for your platform are installed as described
in the [Requirements](README.md#requirements) section of the README.

```bash
# Clone your fork
git clone https://github.com/YOUR_USERNAME/meld-rs.git
cd meld-rs

# Track the upstream repository
git remote add upstream https://github.com/brandochn/meld-rs.git

# Build and run
cargo build
cargo run -- file_a.txt file_b.txt
```

On Windows use the provided scripts (`scripts/build.ps1`, `scripts/run.ps1`) so
that the MSYS2 GTK 4 DLLs are on `PATH`. To build the Windows release packages
(portable ZIP, MSI and setup EXE) locally, run `./scripts/package-windows.sh`
from an MSYS2 UCRT64 shell with the UCRT64 GTK 4 packages, WiX and NSIS
installed.

See [docs/architecture.md](docs/architecture.md) for an overview of the module
structure and the Python Meld to Rust component mapping.

## Feature branch strategy

This project uses a feature branch workflow: `main` is always stable and
protected, and every change — feature, fix, documentation or chore — is made
on its own short-lived branch created from `main` and merged back through a
pull request. **Never commit or push directly to `main`.**

1. Update your local `main` and create a topic branch:

   ```bash
   git switch main
   git fetch upstream
   git merge --ff-only upstream/main
   git switch -c fix/short-description
   ```

2. Use a descriptive branch name with a type prefix:

   | Prefix     | Use for                              |
   |------------|--------------------------------------|
   | `feat/`    | New features                         |
   | `fix/`     | Bug fixes                            |
   | `docs/`    | Documentation only                   |
   | `refactor/`| Code restructuring without behaviour changes |
   | `test/`    | Test additions or fixes              |
   | `chore/`   | Tooling, dependencies, CI            |

   Examples: `feat/tab-titles`, `fix/issue-80-invisible-arrows`,
   `docs/contributing-guide`.

3. Keep commits focused and write clear messages:

   - Use the imperative mood in the subject line (e.g. "Fix …", not "Fixed …")
   - Keep the subject line under 50 characters
   - Add a blank line and a wrapped body (72 columns) when context is useful
   - Reference related issues, e.g. `Closes #123`

4. Push your branch and open a pull request against `main`:

   ```bash
   git push -u origin fix/short-description
   ```

5. Before requesting review, make sure all CI checks pass and fill in the pull
   request template. Rebase or merge `main` into your branch if it becomes
   stale.

6. After the pull request is merged, delete your topic branch. Maintainers may
   request changes before merging.

Direct pushes to `main` are blocked for everyone (including maintainers), force
pushes are disabled, and merging requires a green `Lint and test` CI check.
Requiring approvals from other maintainers is optional while the project is
solo-maintained.

## Local checks

Run these before opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --no-default-features --all-targets
cargo test --no-default-features
```

`scripts/test.sh` runs the non-GUI test suite. Tests that need the `gui`
feature also require a GTK 4 runtime and can be run with `cargo test`.

If you change the message extractor under `tools/extract-msgids`, also run:

```bash
cargo fmt --manifest-path tools/extract-msgids/Cargo.toml --check
cargo clippy --manifest-path tools/extract-msgids/Cargo.toml -- -D warnings
cargo test --manifest-path tools/extract-msgids/Cargo.toml
```

## Code conventions

- Format all Rust code with `cargo fmt` and keep lines at or below 100
  characters.
- Prefer `thiserror` error types and propagate errors with `?`. Avoid
  `unwrap()` and `expect()` in library code; return `Result` instead.
- Do not add `unsafe` code unless it is strictly required and documented.
- Prefer borrowing (`&str`, `&T`) over taking ownership, iterator combinators
  over index loops, enums over boolean flags for modes/states, and traits to
  abstract VCS backends and page types.
- All public types must implement or derive `Debug`.
- Add tests for new functionality and regression tests for bug fixes.

## Translations (i18n)

The `po/*.po` catalogs are vendored from upstream Meld and must not be edited
by hand. If you add or change user-facing strings:

- Extract and verify message IDs with
  `tools/extract-msgids` (`cargo run --manifest-path tools/extract-msgids/Cargo.toml -- --check`).
- Declare dynamic msgids in `tools/extract-msgids/config.toml`.
- Use `scripts/update-po.sh` (dry-run by default, `--write` to update) to add
  new msgids without losing existing translations.

Do not run `msgmerge` on the vendored catalogs. See [po/README.md](po/README.md)
for details.

## Maintainer notes: repository protection

The `main` branch is protected by a GitHub branch protection rule that requires
pull requests and a green `Lint and test` CI check (`.github/workflows/ci.yml`),
while blocking direct pushes and force pushes. This enforces the feature branch
strategy even when the repository has a single maintainer.

To apply or re-apply the rule with the GitHub CLI (`gh auth login` required):

```bash
./scripts/setup-branch-protection.sh
```

```powershell
scripts\setup-branch-protection.ps1
```

The default requires no approving reviews (`REQUIRED_APPROVALS=0`) so a solo
maintainer can still merge their own pull requests. When other maintainers
join, raise it with `REQUIRED_APPROVALS=1 ./scripts/setup-branch-protection.sh`
or `-RequiredApprovals 1` on PowerShell.

Equivalent manual setup: **Settings → Branches → Add branch protection rule**
for `main`, with *Require a pull request before merging*, *Require status
checks to pass before merging* (`Lint and test`), *Require conversation
resolution*, and *Do not allow force pushes* enabled.
