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
   then signed, checked against `deploy/minisign.pub`, and published. The Docker image is
   pushed without waiting for the approval.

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
| CI on every PR (`ci.yml`) | `scripts/check-release-keys.sh`: `deploy/minisign.pub` and `deploy/minisign-next.pub` equal the two keys in `deploy/cuemix-update.sh`, each file's key ID matches its key, and `accepted_keys` is the same in the updater and `deploy/lib/common.sh` |
| CI on every PR (`ci.yml`) | `tests/release-keys/run.sh`: which key may sign which version over which installed version, in the updater and both setup scripts; `--mutants` breaks each rule and must see a check fail |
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

`deploy/minisign.pub` signs the 0.x releases and `deploy/minisign-next.pub` signs 1.0.0 and
later. Updaters and setup scripts accept the next key for any version, and the first key for
major version 0 only, on a host that runs major version 0 or a fresh install (README,
*Releases (maintainers)*). From 1.x, the only way back to 0.x is the local
`cuemix-update --rollback`.

- This repository's `release` environment holds the first key, so it can only publish 0.x: an
  installed updater refuses a 1.x release signed with it.
- An update never replaces `/usr/local/sbin/cuemix-update`. Every host needs the updater of
  0.10.1 before it can install 1.0.0; README, *Updating*, has the command per host.
- `tests/release-keys/run.sh` needs Docker. It runs the real scripts in throwaway containers
  against a fake GitHub (a local certificate and host name) with keys made for the run, so
  `cuemix-update` has no setting that changes its addresses or keys.
  `--old-helper FILE` tests the move from a given older updater.

## Other ways to release

- **Push a tag by hand** (`git tag -a v0.9.1 -m "cuemix-web v0.9.1" && git push origin v0.9.1`)
  still starts `release.yml` directly. the release-tag job then sees the tag and does nothing.
- **Re-start a release** whose run failed before publishing (the tag exists, no release):
  **Actions → Release → Run workflow**, "Use workflow from" = the tag, or
  `gh workflow run release.yml --ref vX.Y.Z`. A tag that already has a release is refused.
- **Dry run:** start `release.yml` on a branch. It builds and checks everything but
  signs and publishes nothing.

## One-time setup

See the README, section *Releases (maintainers)*: the minisign key pair, the
`release` environment (required reviewer, deployments limited to tags `v*`) and its two
secrets. The workflow needs no other repository setting.
