# Security Policy

## Reporting a vulnerability

If you discover a security vulnerability in DonSeTch, **use GitHub's private vulnerability reporting** — do not open a public issue.

**[Report a vulnerability →](https://github.com/dondai44423/donsetch/security/advisories/new)**

This creates a private security advisory that only the maintainer can see. You can include details, reproduction steps, and severity assessment directly in the form. GitHub notifies the maintainer immediately.

Include in your report:

- A description of the vulnerability and its impact.
- Steps to reproduce, or a proof of concept.
- The DonSeTch version (`donsetch --version`).
- Your assessment of severity (low / medium / high / critical).

## Response timeline

| Stage | Target |
|---|---|
| Acknowledgment | Within 72 hours of report |
| Triage and severity assessment | Within 7 days |
| Fix development | Within 30 days (severity-dependent) |
| Patch release | Coordinated with reporter |
| Public disclosure | After patch is available |

If the vulnerability is confirmed, a fix will be released and you will be credited in the advisory (unless you prefer to remain anonymous).

## Scope

DonSeTch is a local MCP server that fetches web pages, searches the web, and crawls sites. Security-relevant areas:

- **TLS handling**: the custom BoringSSL stack, certificate validation, and connection pooling.
- **Script engine**: the embedded V8 that runs challenge or application scripts against a bounded host, inside the DonSeTch process.
- **Browser** (`web_screenshot` and `donsetch doctor`'s launch check and `--stealth --parity` capture): CDP communication and the browser process lifecycle.
- **PDF parsing**: the PDFium FFI layer and untrusted-file handling.
- **Search**: the egress pool, proxy handling, and rate-limit backoff.
- **MCP daemon** covers JSON-RPC input, authentication, HTTP and stdio resource limits.
- **Releases and installation** include build workflows, package provenance, downloaded executables and updates.

[OpenSSF Scorecard](https://github.com/dondai44423/donsetch/actions/workflows/scorecard.yml) runs weekly. Each JSON assessment is available for 30 days.

## Verify a release

From a trusted checkout with the release tag fetched, run `just verify-release v5.7.17`. This uses Python 3.11+, Git with SSH signing support, and an authenticated GitHub CLI. It checks the GitHub attestations against this repository, the CI workflow on `master` and the tag’s commit. The attested manifest binds a one-use SSH public key to that commit. The verifier checks the signed tag with that key, then verifies all five archives, the individual file hashes and the CycloneDX inventory of locked Rust packages and shipped files.

If a Mac build finishes later, the first signed manifest explicitly lists its archive under `deferred`. Only those files can appear in `checksums-darwin.json`. This second manifest and its inventory must verify against the same workflow, version and commit. Full verification requires all five archives. The first publication and its signatures stay unchanged.

While a Mac is queued, `just verify-primary <tag>` runs the same checks on every archive in the first publication. It names any Mac archives excluded from the check. Use `just verify-release <tag>` to cover those downloads too.

For a single download, use `gh attestation verify donsetch-linux-x64.tar.gz -R dondai44423/donsetch --signer-workflow dondai44423/donsetch/.github/workflows/ci.yml --source-ref refs/heads/master`. To check an installed copy, compare `sha256sum /path/to/donsetch` with the file hash in the verified manifest for that platform. A checksum downloaded alongside an archive alone cannot authenticate it.

### Who publishes what

The release workflow signs the tag and publishes from `master` after the [release gates](CONTRIBUTING.md#ci--releases-githubworkflowsciyml) pass. Only `dondai44423` can push directly to `master`. The [public rulesets](https://github.com/dondai44423/donsetch/rules) require a current [code owner](.github/CODEOWNERS) review and a passing `gate` check for other contributors. Nobody can force-push or delete `master`, move a `v*` tag or delete one. Published fixes get a new version.

- The npm maintainer is `dondai1234`. The publish job verifies the tag and manifest before embedding the hashes in `package.json` under `donsetchRelease`. Check `npm view donsetch@5.7.17 dist.attestations` for registry provenance. The publishing workflow requires a short-lived GitHub identity. If npm rejects it, the job fails and retains a signed package for [manual recovery](CONTRIBUTING.md#ci--releases-githubworkflowsciyml). The workflow has no npm token fallback. The launcher checks both the downloaded archive and files reused from the package or cache. An explicit absolute `DONSETCH_BINARY` or an existing installation found on PATH is operator-managed.
- The CLI updater and Hermes read the versioned pins from `registry.npmjs.org`. For an explicitly deferred Mac archive only, they and the npm launcher check `donsetch@<version>-darwin.0` for the matching version and source commit. This metadata package runs no installation code. The launcher can save the verified hashes beside a writable package. A read-only installation checks the registry once per process. A missing or mismatched pin stops installation. A mirror changes where bytes come from, never which bytes qualify. Installations managed by npm should upgrade with npm so the package pin advances with the binary.
- The image workflow verifies the same two Linux archives and attaches BuildKit provenance and an SBOM. Check `gh attestation verify oci://ghcr.io/dondai44423/donsetch:5.7.17 -R dondai44423/donsetch --signer-workflow dondai44423/donsetch/.github/workflows/docker-publish.yml`.

These checks depend on the repository, trusted build jobs, npm registry and your local machine. They cannot detect a malicious change already accepted into the build or protect a machine another user can modify as you. GitHub attestations do not grant Apple notarization or Windows Authenticode code signing. DonSeTch leaves Gatekeeper quarantine flags intact.

### Windows binaries and antivirus checks

Windows releases (`donsetch.exe`) embed full `VS_VERSION_INFO` metadata (`CompanyName`, `OriginalFilename`, `InternalName`, 4-part `FileVersion`), an `asInvoker` `RT_MANIFEST`, and ASLR/DEP hardening, and attach child browser processes to Windows Job Objects via documented Win32 startup attributes (`PROC_THREAD_ATTRIBUTE_JOB_LIST` and `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`). Release builds are verified automatically for these PE properties before packaging, and every archive ships with GitHub build provenance attestations and npm SHA-256 pins.

Because Windows release binaries do not yet carry a paid Authenticode certificate, newly published versions can still trigger unsigned-binary reputation warnings in Windows Defender or third-party scanners. Verify the downloaded binary against the signed release manifest (`gh attestation verify` or `sha256sum` against `donsetchRelease` in `npm view donsetch@<version>`) before allowing or excluding it.

## Out of scope

- Bypassing anti-bot protections on specific sites (that's the tool's purpose, not a vulnerability).
- Rate-limiting or blocking by search engines (expected behavior, not a vulnerability).
- Captcha-solving (intentionally not implemented — not a vulnerability).

## Security posture

DonSeTch defaults to a local stdio MCP process. Optional HTTP transport opens
an explicitly configured listener and supports bearer-token authentication.
Do not expose an unauthenticated listener to untrusted networks.

The default research tools need no API keys or accounts. Optional BYOK
providers store user-supplied credentials in their own config. The fetch state
stores clearance cookies in the local state directory. Credential-bearing state uses
owner-only file permissions on Unix; Windows relies on the state directory's
OS access controls. Cached pages and downloaded model files also live locally.

### Network and local data

There is no telemetry endpoint. The data sent depends on the command.

| Operation | Destination and data |
|---|---|
| Fetch, crawl and screenshot | Requested sites, their redirects, page resources and selected interfaces receive requests. Browsers also load site scripts. Configured proxies see destinations. With [proxy DNS](docs/proxies.md#who-resolves-the-destination) enabled, each proxy must block names that resolve to private networks. |
| Search | Queries go to the [enabled sources and providers](docs/tools.md#search), including keyless endpoints. Use `donsetch search --sources` to inspect the installed set. Reading results contacts their sites. |
| Diagnostics | The stealth check contacts `tls.peet.ws`. Proxy tests query `api.ipify.org` through the chosen proxy. |
| Install and update | GitHub release feeds, API and asset hosts supply versions and archives. npm supplies package metadata and pins. Optional standalone Bladebro installation uses a fixed GitHub release verified against built-in digests. |
| PDF and OCR | Builds download PDFium and optional ONNX libraries. OCR fetches model files from `www.modelscope.cn` on first use. Document processing is local. |

The [state layout](docs/architecture.md) includes the fetch cookie jar, cache, browser profiles and saved page data. On Unix the default fetch state directory is owner-only (`0700`) and the state file uses `0600`. Treat cache backups, configuration, saved requests and screenshots as private. HTTP MCP checks Host, Origin and configured authentication before reading a request body. A body is limited to 2 MiB and 10 seconds. A full server returns a busy response.

Fetch rejects URLs containing a username or password and does not perform
HTTP Basic Auth. The local reader runs page scripts in embedded V8. Fetch
and crawl can also render pages in Bladebro unless you disable browser
fallback with `donsetch browser off`. `web_screenshot` and
`donsetch doctor --stealth --parity`
(which loads tls.peet.ws) run page
JavaScript inside the installed Chromium-family browser, so that browser and
the operating system should be kept current.

HTTPS connections verify peer certificates against
the configured trust store and refuse the known compromised CA keys listed
in the transport. This incident blocklist is not a general OS revocation or
Certificate Transparency implementation. HTTP/3 is retired in v5; its legacy
configuration keys are accepted but have no effect.
