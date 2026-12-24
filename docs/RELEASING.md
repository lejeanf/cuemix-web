# Releasing cuemix-web

A release is **one pull request and one approval**. The version bump goes through a
normal PR. Merging it into `main` tags the release and builds it. The maintainer then
approves the `release` environment, which lets the signing job read the key and the
release be published.

## Steps

1. **Bump the version** on a branch (a fresh `release/vX.Y.Z` from `main`, or the feature
   branch itself):

   ```sh
   scripts/bump-version.sh 0.9.1          # or 1.0.0-rc.1 for a pre-release
   ```

   It sets the version in `Cargo.toml`, `Cargo.lock`, `frontend/package.json` and
   `frontend/package-lock.json`. It also turns the `## [Unreleased]` section of
   `CHANGELOG.md` into `## [0.9.1] - <today, UTC>`, with a new empty `[Unreleased]`
   above it. It refuses an empty `[Unreleased]` section, a version older than the current
   one, and a tag that already exists. Commit the result as `chore(release): 0.9.1` and
   open the PR.

   If the release fixes a security hole or a serious bug, raise the version floor in the
   same PR. The floor lives in `deploy/min-version`, `MIN_PIN_VERSION` in
   `src/web/update.rs` and `MIN_VERSION` in `deploy/cuemix-update.sh` (see
   `docs/ARCHITECTURE.md`, D31). CI checks that the three agree.

2. **Merge the PR** once CI is green. CI's `One version everywhere` step
   (`scripts/check-version.sh`) fails a bump that misses a file or the CHANGELOG section.

3. **Approve the release.** On the merge, CI's *Tag and start the release* job (it needs *CI passed*, so it runs only once every CI job on that commit succeeded) tags the merge commit
   `vX.Y.Z` and starts `release.yml` on that tag. The release workflow builds everything,
   then stops at **Sign release files** and waits for the `release` environment approval
   (GitHub sends the reviewer a notification). Open the run under **Actions → Release**,
   check the tag and the build, and click **Review deployments → Approve**. The files are
   then signed, checked against `deploy/minisign.pub`, and published. The Docker image job
   runs after the release is published and sits behind the same environment, so GitHub asks
   for a second approval before it is pushed.

   A version containing `-` (for example `1.0.0-rc.1`) is published as a **pre-release**
   and does not move the Docker `latest` tag.

### Preparing the bump PR

Preparing a release covers steps 1 and 2 only:
- run `scripts/bump-version.sh`;
- check that the `[Unreleased]` notes describe the release;
- open the PR and resolve any merge conflicts.

Tags are never pushed by hand and the `release` environment is approved only by the
maintainer: the approval in step 3 is the single manual validation.

## What the pipeline checks

| Where | Check |
|---|---|
| CI on every PR (`ci.yml`) | `scripts/check-version.sh`: Cargo.toml = Cargo.lock = package.json = package-lock.json, a dated CHANGELOG section for that version, `deploy/min-version` ≤ version |
| `ci.yml` release-tag job (push to `main` changing `Cargo.toml`, after *CI passed*) | the same checks; does nothing if `vX.Y.Z` already exists; refuses a version older than the newest `v*` tag |
| CI on every PR (`ci.yml`) | `scripts/check-release-keys.sh`: `deploy/minisign.pub` equals `MINISIGN_PUBKEY` in `deploy/cuemix-update.sh`, its key ID matches its key, no second key is left (`minisign-next.pub`, `MINISIGN_PUBKEY_NEXT`), and `accepted_keys` is the same in the updater and `deploy/lib/common.sh` |
| CI on every PR (`ci.yml`) | `tests/release-keys/run.sh`: only the release key, under the exact file name, installs, in the updater and both setup scripts; the floor and its tag-bound `min-version`; `--mutants` breaks each rule and must see a check fail |
| CI on every PR (`ci.yml`) | `tests/packaging/run.sh`: Docker, `.deb`, `linux-setup.sh` and `proxmox-setup.sh` each install, save a preset, restart and read it back; `--mutants` breaks each install and must see the named check fail |
| CI on every PR (`ci.yml`) | `tests/packaging/workflows.py`: the Docker push needs `sign` and `publish` and the `release` environment; `sign` keeps that environment; the tag job needs *CI passed*, which needs every job, security scans included |
| `release.yml` preflight | the same checks plus tag = version; refuses a tag that already has a GitHub Release |
| `release.yml` sign | every signature verifies against `deploy/minisign.pub` with the trusted comment `cuemix-web <file name>` |
| `release.yml` publish | refuses again if a release with that tag appeared while the run waited for approval |

The `release tags` ruleset also forbids updating or deleting `v*` tags, so a published
version can never point at other code.

## Why it is built this way

- **The signing key stays behind a human.** `MINISIGN_SECRET_KEY` and `MINISIGN_PASSWORD`
  are secrets of the `release` environment only: required reviewer, deployments from tags
  `v*` only. Only the `sign` job reads them. It runs no third-party build code and has a
  read-only token. Merging a PR is not enough to sign anything, and `GITHUB_TOKEN` cannot
  approve a deployment.
- **Tag, then dispatch.** A tag created with `GITHUB_TOKEN` does not start other workflows.
  `workflow_dispatch` is the documented exception, so CI's release-tag job starts
  `release.yml` explicitly on the new tag. The release run's ref is `refs/tags/vX.Y.Z`,
  exactly as for a tag pushed by hand, so the environment's "tags `v*` only" policy did
  not have to be widened to `main`.
- **Least privilege.** The release-tag job of `ci.yml` has `contents: write` (create the tag) and
  `actions: write` (start the release). It runs no npm or cargo code: only the
  repository's own shell script, `node` to read JSON, and `gh`. In `release.yml`, the
  jobs that run third-party build code keep a read-only token. Only `publish` can write
  the release and only `docker` can push the image. Every action is pinned by commit
  SHA, release builds use no caches, and no workflow uses `pull_request_target` or exposes
  secrets to PR runs.
- **No PAT or GitHub App.** Nothing new to store or rotate.

## Release keys

`deploy/minisign.pub` (`0C1985ECA5045AF1`) signs every release from 1.0.0 on, and the
updaters and setup scripts accept no other key (README, *Releases*). The 0.x
releases were signed by an earlier key; from 1.x, the only way back to 0.x is the local
`cuemix-update --rollback`.

- The `release` environment holds the secret half of `deploy/minisign.pub`.
- The `sign` job signs `min-version` with the tag in its trusted comment
  (`cuemix-web min-version vX.Y.Z`) and checks every signature before anything is published.
- An update never replaces `/usr/local/sbin/cuemix-update`. A host needs the updater of 0.10.1
  or later to install 1.x releases. The floor is 1.0.1: built into the updater of 1.0.1, read
  from the signed `min-version` by the updater of 1.0.0, unknown to older ones; README,
  *Updating*, has the refresh command per host.
- `tests/packaging/run.sh` needs Docker, `cargo-deb` and a static x86_64 musl binary in
  `PACKAGE_BINARY`. `linux-setup.sh`, `proxmox-setup.sh` and the `.deb` run in a privileged
  Debian 12 container with systemd; `pct`, `pveam`, `pvesm`, `pveversion` and `ifreload` are
  stand-ins, so the Proxmox container itself is that same machine.
- `tests/release-keys/run.sh` needs Docker. It runs the real scripts in throwaway containers
  against a fake GitHub (a local certificate and host name) with keys made for the run, so
  `cuemix-update` has no setting that changes its addresses or keys.

## Other ways to release

- **Push a tag by hand** (`git tag -a v0.9.1 -m "cuemix-web v0.9.1" && git push origin v0.9.1`)
  still starts `release.yml` directly. the release-tag job then sees the tag and does nothing.
- **Re-start a release** whose run failed before publishing (the tag exists, no release):
  **Actions → Release → Run workflow**, "Use workflow from" = the tag, or
  `gh workflow run release.yml --ref vX.Y.Z`. A tag that already has a release is refused.
- **Dry run:** start `release.yml` on a branch. It builds and checks everything but
  signs and publishes nothing.

## One-time setup

The `main` branch ruleset requires the status check **CI passed**, which covers every CI job.

1. Generate the key pair on your own machine, with a password: `minisign -G -p minisign.pub -s cuemix-release.key` (Debian 12 or Ubuntu 23.04 and newer: `apt install minisign`). Keep `cuemix-release.key` and its password offline as a backup.
2. Commit `minisign.pub` as `deploy/minisign.pub` and put its second line in `MINISIGN_PUBKEY` in `deploy/cuemix-update.sh`. CI checks that both hold the same key (`scripts/check-release-keys.sh`).
3. In GitHub: **Settings → Environments → New environment** `release`, add yourself as **required reviewer**, limit deployments to tags `v*`, and add two environment secrets: `MINISIGN_SECRET_KEY` (the whole content of `cuemix-release.key`) and `MINISIGN_PASSWORD`.

The workflow needs no other repository setting. Changing the key needs a hand-over release, signed with the current key, whose updater also trusts the new one; every host then refreshes its updater (see [Updating](#updating)), since an installed updater only trusts the key it was installed with. A host rolled back to 0.x (`--rollback`, or a failed update) keeps its updater and installs 1.x releases again.
