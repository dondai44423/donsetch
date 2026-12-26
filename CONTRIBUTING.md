# Contributing to DonSeTch

DonSeTch is licensed under AGPL-3.0-only; all contributions are accepted under that license. Coding agents and their operators should also read [AGENTS.md](AGENTS.md).

## Prerequisites & build shapes

Install the [native build prerequisites](docs/setup.md#build-from-source) on the build host. The edit loop uses `just`, `cargo-nextest`, Python 3.11+ and a POSIX shell.

## Development workflow

**Run `just` first, from the repository root.** It prints the selected runner. In a checkout configured for remote work, the following split applies to people and agents, including when reproducing an issue.

| Where | Work |
|---|---|
| Editing machine | Read and edit files, use `just fmt` to format, review diffs and handle Git and GitHub. |
| Build server | Compile, lint, test, build packages, run binaries, reproduce issues, benchmark and run browser probes. |

Use the recipes below from the editing machine. For any other check use `just on <command> [args...]`. For example, run `just bin` and then `just on target/fast/donsetch --version`. To run a pipeline or expand variables on the server, quote the whole script as one argument to `just on sh -ec '…'`.

The runner copies current sources, including uncommitted edits, when a queued job starts. The server copy is disposable. Keep code changes in the editing checkout. Inspect build outputs with `just on` and disk use with `just space`. Keep credentials, browser profiles and private captures out of test inputs. Record which machine ran each reproduction.

**If the runner is missing, unexpected or unreachable, stop and report the failure.** Never bypass the runner, retry locally or use an old laptop binary. `git config --local --get build.runner` shows the selected executable. A machine can require its absolute path in `~/.config/build-runners/donsetch`. The workflow checks this file even in a new clone. Independent contributors and CI without either setting run on their own machine.

Run `just dev <module-or-file>` while editing. It compiles the selected test target, runs matching tests in separate processes and fails on zero matches. No preliminary check or build is needed. Run one Cargo command at a time per checkout because concurrent builds wait on the same target directory.

| Change | Command |
|---|---|
| Product unit | `just dev search::coverage` or `just dev src/crawl/frontier.rs` |
| OCR or HTTP | `just dev-full src/mcp/http.rs` |
| Fetch crate | `just dev crates/fetch/src/cache_tests.rs` |
| CLI entry point | `just dev src/main.rs` |
| Integration test | `just dev tests/it/fetch_views.rs` |
| Name across product targets | `just t <filter>` or `just tf <filter>` with OCR and HTTP |
| Installer or Hermes | `just npm-test` or `just hermes-test` |
| Type checking only | `just check` for core or `just check-all` for all targets with OCR and HTTP |
| Live CLI smoke | `just bin` builds `target/fast/donsetch` on the build machine |
| Release behavior | `just bin-dist` builds the shipped profile or `just tdist <filter>` runs an optimized test |
| Handoff | `just ready` for a handoff. For a push the enabled hook chooses checks automatically. |

**A scope matches test names.** A file selects its conventional Rust module. Use the test module when the tests live elsewhere. A library root or integration entry point selects that entire target. If a change affects callers, run their scope too. `just dev` uses [a test-only crate](crates/units/modules.rs) for independent modules. It compiles the original source and tests without linking the network, V8 or PDF stack. Wider scopes and `dev-full` use the product. The workspace suite always exercises the production modules. `just loop-report <scope>` times two runs and stops on failure.

**Finish once.** `just ready` checks local commits since the common ancestor with `origin/master` and uncommitted changes, including new files. The push hook uses the outgoing commit range and checks for private files, debug probes, JavaScript syntax and matching versions. Docs need no build. Installer and plugin edits run their own tests in parallel with any Rust checks. Other edits run `just all` for storage, fixtures, routing, formatting, locked core compilation and full-feature Clippy. CI also lints the core build.

- Use `just test` for the full default workspace suite. Bare `cargo test` shares process state and builds another profile.
- Measure test execution separately from queue and transfer time. Run a heavy case with `just th <filter>` or the nightly set with `just heavy`. [Test budgets](tests/budget.json) cover duration, CPU and fixture size. `just budget` measures them and `just ratchet` tightens them.
- On Linux x64, `just seed-v8` after a product build copies the verified V8 library into Cargo’s shared download cache for fresh targets and worktrees. It leaves existing entries alone.
- The [resource wrapper](scripts/budget.sh) limits parallel jobs, supports `BG_JOBS` and `BG_CORES` and uses sccache when installed. `just space` reports disk usage. The [storage guard](scripts/guard.sh) keeps incremental work for two weeks between edits. At the storage limit it retires stale binaries first and shortens retention to three days.

### CI & releases (`.github/workflows/ci.yml`)

For a [release verification](SECURITY.md#verify-a-release), fetch the signed tag and run `just verify-release <tag>`. To compare a rebuild, check out the tag on the matching OS and architecture, use the pinned Rust toolchain, and follow the `build` matrix’s runner, feature flags, `RUSTFLAGS`, `dist-thin` profile and companion staging. Run `just compare-release <tag> <platform>` with that payload in `target/dist-thin`. Packaging fixes the order, permissions, timestamps and ownership. Compiler, SDK and linker differences can still change binary bytes.

Contributor pull requests need [code owner](.github/CODEOWNERS) approval after the latest changes, resolved review threads and a passing **`gate`** check against current `master`. Only skips selected by the CI plan are valid. A runner that never starts a required job blocks the check. The [release policy](SECURITY.md#who-publishes-what) describes the maintainer exception.

| Trigger | Pipeline work |
|---|---|
| Docs-only push or PR | Skips compile/test; `gate` passes immediately |
| npm or Hermes changes alone | Installer and plugin tests without a Rust build |
| Other code push or PR | `lint` (fmt, cargo-deny, static budget, clippy with and without `ocr,http`) + Linux x86_64 test suite |
| Platform changes, including browser fallback and screenshots (see [file selection](scripts/changes.py)) | Above + Windows x86_64 platform suite |
| Release commit | Linux and Windows suites, five parallel native builds with payload and PDF checks |
| Nightly | Release checks plus Mac unit tests, heavy suites and fuzzing |

Newer `master` pushes cancel unfinished non-release runs. Dependabot groups weekly minor and patch updates by ecosystem. To rehearse the release checks on a branch without publishing, run `gh workflow run ci.yml --ref <branch> -f platforms=true -f build=true`.

Mac runners are outside the PR and release gates. The standalone Mac suite runs nightly or with `platforms=true`. Each native build must pass `scripts/gates.sh` and `scripts/check_pdf.py` before its archive becomes available. The [shared build action](.github/actions/build/action.yml) uploads the checked bytes last.

- **Windows & cross-checking:** native Windows CI (`msvc`) is authoritative because embedded V8 prevents a full Linux→Windows cross-check; `Justfile` retains `just win-check-core` / `just win-check` (`mingw-w64`) for partial `#[cfg(windows)]` checks. On Windows, run `just` inside Git Bash or wrap `just` in PowerShell `$PROFILE` (`function just { just.exe --shell "C:\Program Files\Git\bin\sh.exe" @args }`) — never add Git's `usr\bin` to global `PATH`.
- **Shipping (maintainer)** — On `master`, commit the fixes and the matching changelog section locally. Run `just ship <version>` once. It checks the remote branch and tag, updates all three manifests, resolves the lockfile offline on the configured build host and pushes the commits together. The release requires Linux and Windows. It includes each Mac archive already available. npm and Docker publish independently.
- **Later Mac downloads** — The same run attaches the outstanding Mac archives and their [verified checksums](SECURITY.md#verify-a-release) without replacing files or moving the tag. The checksum package uses the npm `darwin` tag. It cannot advance `latest`. To retry that publication only, run `gh workflow run npm-publish.yml --ref master -f tag=v<version> -f darwin=true`.
- **Runner timeouts** — When GitHub confirms a runner was never assigned and no other check failed, [automatic recovery](.github/workflows/ci-retry.yml) retries the affected jobs and their dependents up to five attempts in total. Mac builds for a published release can finish even after a newer push. Apple Silicon alternates between macOS 15 and the current image. Successful jobs keep their results. Manual cancellations and failing builds or tests stop recovery.
- **Publication check** — `just runs` shows the current commit’s jobs, failed steps and published versions. Once GitHub publishes, fetch the tag and run `just verify-primary <tag>` to check the first downloads without waiting for any remaining Mac runners. Use `just runs <tag>` to follow delivery after moving on to other commits.
- **Recovery** — For other transient failures, use `gh run rerun <id> --failed`. For code failures, push a fix. The same version can be retried until its tag exists.
- **npm trusted publishing** — In the [package settings](https://www.npmjs.com/package/donsetch/access), authorize GitHub Actions for `dondai44423/donsetch`, workflow `npm-publish.yml`, with an empty environment and direct `npm publish` enabled. Confirm with two-factor authentication. [npm expires a new entry](https://github.com/npm/documentation/blob/main/content/packages-and-modules/securing-your-code/trusted-publishers.mdx#trusted-publisher-configuration-expiry) unless it publishes successfully within two days.
- **Check npm access** — Run `gh workflow run npm-publish.yml --ref master -f verify_only=true` against the latest published release. This checks the GitHub identity and registry provenance without uploading. If the identity exchange returns 404, check for a missing, expired or mismatched trusted publisher. After fixing it, rerun the original failed job with `gh run rerun <run-id> --failed` if the version is still unpublished.
- **Manual npm recovery** — The workflow keeps the signed package from a failed upload for 30 days. Fetch the release tag, sign in to npm locally and use `just recover-npm <tag> <run-id>` with the original npm run. This checks the release, signer, commit and embedded hashes before publishing those exact bytes. It refuses a version already on npm. Verify the registry signature and provenance with `npm audit signatures` in a clean project that installed the version.

## What belongs in DonSeTch

**Welcome:**
- Reproducible bug fixes paired with a regression test.
- Keyless search sources and fixes to existing optional BYOK providers (without weakening keyless search).
- Measured fetch improvements inside **identity, state, request contract, or egress** backed by a live witness ([AGENTS.md](AGENTS.md#the-fetch-path-has-a-shape)).
- PDF edge cases (corrupt encodings, complex tables, forms) and measured performance wins.

**Out of scope:**
- New built-in BYOK search providers (use the [executable search plugin interface](docs/tools.md#search-plugins) instead).
- Features requiring API keys/accounts on the default path, Python/Node runtime dependencies, interactive captcha solvers, login/session vaults, or bulk-scraping features.

## Pull requests & issues

1. Branch from `master` (`feat/…`, `fix/…`, `docs/…`) and use Conventional Commits (`feat(search): …`, `fix: …`, `docs: …`, `!` for breaking changes).
2. Place unit tests in inline `#[cfg(test)]` modules and integration tests under `tests/it/` (registered in `tests/it/main.rs` so they share one test binary — never add new top-level `tests/*.rs` binaries).
3. Follow the [development workflow](#development-workflow) and ensure CI `gate` is green.

When filing issues, identify where the command ran, redact secrets and include `donsetch --version`, the target URL or query, and the `[meta]` JSON receipt (`verdict` for walls; `engines` and `weak` for search).

## Maintainers & CODEOWNERS

Subsystem reviewers advise on their areas. Only maintainers listed in [CODEOWNERS](.github/CODEOWNERS) can give the required approval.

| Role | GitHub | Scope |
|---|---|---|
| Maintainer | `@dondai44423` | Repository-wide |
| Co-maintainer | `@Mart-Bogdan` | Search, fetch, ghost, release scripts and GitHub workflows |
| Co-maintainer | `@mnaza` | Search/BYOK, PDF, transport, cookies |
| Subsystem reviewer | `@adaaaaaaaaaaaaaaaaaaaaaa` | MCP surface, `src/spec.rs`, `tests/` |
| Subsystem reviewer | `@imonlinux` | `Dockerfile`, `docker-compose.yml`, HTTP MCP |
