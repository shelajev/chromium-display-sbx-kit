# Maintaining the Chromium kit

## How it works

`chromium-display.yaml` is the v3 descriptor, `chromium-display.dockerfile`
builds the content. Everything lives under `/opt/sbx-chromium`:

| Path | What |
| --- | --- |
| `chromium/` | Debian's Chromium, pinned (`chromium`, `chromiumDebianRevision` args) |
| `lib/` | the library closure Chromium and node link, minus glibc |
| `share/fonts`, `etc/fonts` | Liberation, DejaVu, Noto Color Emoji and a private fontconfig config |
| `share/X11/xkb` | keyboard data for the Wayland client |
| `node/`, `chrome-devtools-mcp/` | the MCP server (pinned, `devtoolsMcp` arg) and its runtime |
| `bin/` | `sbx-automation`, `sbx-chromium`, `sbx-chrome`, `sbx-browser-mcp`, `sbx-browser-register` |

Outside the prefix the overlay adds only symlinks in `/usr/local/bin` — nothing
under `/home`. MCP registration can't be a layer (each agent kit also writes
those files), so a create-time hook merges the entry in after the agent's own
hooks (`integrates:` orders them), and a boot-time hook re-adds it if an agent
rewrote its config. Both leave an entry you changed alone.

The one base requirement is **glibc ≥ 2.41** (Debian 13 or newer), which every
`dhi.io/sbx-templates` base meets.

### Building it

The build proves what it ships: it assembles the overlay on a bare
`dhi.io/debian-base` (glibc and little else), checks every library resolves,
renders a page with text, starts the shared browser, and drives the MCP server
over stdio through a WebMCP tool call. Only then is the overlay copied out.

```bash
docker buildx build . -f chromium-display.yaml \
  --platform linux/amd64,linux/arm64 --push \
  -t docker.io/olegselajev241/sbx-chromium-display:2.0.0 \
  -t docker.io/olegselajev241/sbx-chromium-display:latest
```

Building inside a sandbox (or behind any TLS-intercepting proxy), hand the
build the proxy's CA as a secret; it is mounted only for the download steps and
never lands in a layer:

```bash
docker buildx build . -f chromium-display.yaml \
  --secret id=proxy-ca,src=/etc/ssl/certs/ca-certificates.crt ...
```

**Bumping Chromium:** Debian drops superseded security builds from the mirror,
so the pin eventually stops resolving and the build fails with `Version ... not
found`. Update the `chromium` and `chromiumDebianRevision` defaults in
`chromium-display.yaml` to the current trixie-security version.

### Local development

Point `--kit` at this directory; `sbx` builds it with your local Docker (Docker
Desktop must be running) and caches the result by source hash:

```bash
cd ~/your-project
sbx run docker.io/docker/sbx-kit-claude:2.1.278 --display \
  --kit ~/path/to/chromium-display-sbx-kit \
  --name claude-browser .
```

`run.sh` wraps the same command.

### CI and releases

- `.github/workflows/validate.yml` runs on every push to `main`: it builds the
  kit (which runs the smoke test), checks it with `kit-tck`, and audits file
  ownership.
- `.github/workflows/publish.yml` runs on any `v<version>` tag, builds
  `linux/amd64` and `linux/arm64` each on a native runner (Chromium's smoke
  test does not survive QEMU), and merges them into
  `docker.io/$DOCKERHUB_USERNAME/sbx-chromium-display:<version>`, plus
  `:latest` unless the tag is a pre-release (`v2.2.4-rc1`). The tag is passed
  into the descriptor as `kitVersion`, so it is also the version inside the
  image.
  It needs the repository variable `DOCKERHUB_USERNAME` and the secret
  `DOCKERHUB_TOKEN`.

To release, tag and push — no file to edit:

```bash
git tag v2.0.0
git push origin v2.0.0
```

## Weekly dependency maintenance

**Weekly pin
maintenance** runs every Monday at 08:17 UTC, or through `workflow_dispatch`.
Scheduled runs propose updates; manual runs default to a report-only dry run.
The report and JSON artifact distinguish `no-change`, `update` and `failure`.
For a local read-only check (Node 24, curl, xz, dpkg and Docker Buildx required):

```sh
node tools/maintain-pins.mjs --dry-run
```

The tool reads Debian's trixie/security/updates package indices, the official
npm registry, the Go module proxy, and Docker Hub/DHI OCI APIs. It updates
Chromium and its Debian revision together, chrome-devtools-mcp, kit-tck, and
the three pinned base/builder image digests. OCI metadata is read with
`docker buildx imagetools inspect`, using Docker's existing registry resolver
for authentication challenges and redirects. The updater does not read credential
stores, implement token authentication, or log registry response bodies. It hashes
raw indices itself and resolves configs from the immutable index digest; Buildx
verifies platform/config content against the descriptors. Both amd64 and arm64 must exist
for shared Chromium and OCI pins. Debian versions use dpkg ordering; TCK
milestones use semantic version ordering. MCP updates must retain the bundled
launcher path, dependency-free packaging and a recognized Node 24-compatible
engine range. A changed packaging contract is reported for human review.

New pins must be at least seven days old. Debian uses the newer package
Last-Modified time across the two architectures; npm uses registry release
time; Go uses module proxy Time; OCI uses the newer platform config creation
time. These are upstream metadata observations, not claims about a security
advisory's publication date. A younger release is held with its exact maturity
time. Current pins are checked for disappearance. A vanished Debian pin must
have a mature common replacement or the run fails with recovery instructions;
there is no silent age relaxation, downgrade or single-architecture fallback.
An unreachable/invalid source also fails before any pin files are written.

For an urgent security fix, manually dispatch from `main` with `dry_run=false`,
`urgent_security_allow` set to comma-separated **exact** targets, such as
`chromium=156.0.8078.90-1~deb13u2`, and a nonempty `security_justification`
naming the advisory and reason. Supported component names are `chromium`, `nss`,
`devtoolsMcp`, `kit-tck`, `debian`, `debian-base`, and `node`; OCI targets use
the full `sha256:...` digest. Exceptions are audited prominently in the report
and PR and are rejected on schedules, without a reason, or when unused.
MCP releases younger than seven days cannot be excepted: the recipe's
`NPM_CONFIG_MIN_RELEASE_AGE=7` guard remains mandatory.

An update is built on native `ubuntu-24.04` (amd64) and `ubuntu-24.04-arm`
(arm64), running the recipe's browser/CDP/MCP/WebMCP smoke tests, kit-tck,
ownership audit, script checks and regression fixtures. Only after both pass
does the workflow replace the fixed `automation/weekly-maintenance` branch
using a force-with-lease and create or refresh one PR to `main`. Identical
trees avoid redundant pushes. If main changed while testing, proposal fails
and requires a rerun. A no-change run closes an obsolete open maintenance PR.
Failure reports remain available in the Actions summary/artifact. Review and
merge remain manual; grouped weekly Dependabot Actions updates are preserved.

GitHub prerequisites (owners verify these; this change does not alter settings):

- Actions and the pinned public actions must be allowed by repository and
  organization policy, with access to both native runner labels.
- Under **Settings → Actions → General → Workflow permissions**, enable
  **Allow GitHub Actions to create and approve pull requests** if permitted
  by organization policy. The proposal job requests `contents: write`,
  `pull-requests: write`, and `actions: write`; the other jobs use read access.
  PR creation errors point to this setting. GitHub PR and dispatch operations
  need no PAT or new secret.
- The detection runner must be able to resolve `dhi.io/debian-base:trixie-dev`
  and `dhi.io/node:24-debian13-dev` through its existing Docker/Buildx route.
  [Docker documents DHI Community pulls as authenticated](https://docs.docker.com/dhi/how-to/use/).
  A successful native build or SBX updater run does not establish hosted
  maintenance access. The workflow sets up Buildx, but provisions no new login,
  credential or secret. If its existing route lacks access, maintenance fails
  closed with a sanitized resolver diagnostic; an owner must resolve that
  authentication prerequisite. No registry or pin check is skipped.
- Branch rules must permit the workflow identity to write the dedicated bot
  branch and force-update it. Main protections remain in effect.
- Both workflows must exist on the default branch before manual dispatch;
  schedules run the default branch and may be delayed by GitHub. This
  maintenance workflow intentionally accepts dispatch only from `main`.

A push made with `GITHUB_TOKEN` does **not** trigger downstream push workflows.
`workflow_dispatch` **is an exception** and can start a run using that token
with Actions write permission. After maintaining the PR, the workflow explicitly
dispatches `validate.yml` on the proposed branch, giving checks on the branch
commit in addition to the pre-proposal artifact tests. A maintainer with write
access can also run:

```sh
gh workflow run validate.yml --ref automation/weekly-maintenance
```

A human/App/PAT push to that branch can trigger its allowed push route.
There are no PR-event Actions or automatic merges. Actual repository permissions,
GitHub dispatch execution and native SBX behavior require host verification;
local fixtures do not establish these.

Official references: [GitHub workflow triggering and token exceptions](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow),
[manual dispatch and branch selection](https://docs.github.com/en/actions/how-tos/manage-workflow-runs/manually-run-a-workflow),
[repository Actions permissions](https://docs.github.com/en/repositories/managing-your-repositorys-settings-and-features/enabling-features-for-your-repository/managing-github-actions-settings-for-a-repository),
[Debian version ordering](https://www.debian.org/doc/debian-policy/ch-controlfields.html#version),
[npm metadata](https://registry.npmjs.org/chrome-devtools-mcp),
[Go proxy protocol](https://go.dev/ref/mod#goproxy-protocol), and
[OCI image index platforms](https://github.com/opencontainers/image-spec/blob/main/image-index.md),
[Buildx metadata inspection](https://docs.docker.com/reference/cli/docker/buildx/imagetools/inspect/), and
[registry authentication challenges](https://docs.docker.com/reference/api/registry/auth/).
