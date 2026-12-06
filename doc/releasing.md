# Releasing neomaster

Releases are made by [release-please](https://github.com/googleapis/release-please-action)
(`.github/workflows/release-please.yml`, `release-please-config.json`,
`.release-please-manifest.json`).

## One version for the whole workspace

Every crate inherits `version.workspace = true`, so a release bumps the single
`[workspace.package] version` in the root `Cargo.toml`, and the tag is plain `vX.Y.Z`. The
release-please "rust" strategy can't do this (it wants a `[package]` in the root manifest and
doesn't expand `crates/*`), so the config uses the "simple" strategy with a TOML extra-file for
`$.workspace.package.version`. The simple strategy also keeps a `version.txt` at the root.
A follow-up job runs `cargo update --workspace` on the release PR branch so `Cargo.lock` carries
the new version too.

## Commit messages

release-please reads [Conventional Commits](https://www.conventionalcommits.org/) on `master`.
Since PRs are squash-merged, the **PR title** is what counts:

- `fix: ...` makes a patch release, `feat: ...` a minor release.
- `feat!: ...` (or a `BREAKING CHANGE:` footer) is a breaking change; before 1.0 it bumps the
  minor version, not the major (`bump-minor-pre-major`).
- `chore:`, `ci:`, `docs:`, `refactor:`, `test:` and titles without a type don't trigger a release
  and don't appear in the changelog.

A scope is fine and reads well in the changelog: `fix(masterlink): ...`, `feat(ui): ...`.

To force a particular version, put `Release-As: 1.0.0` in the body of a commit on `master`.

## What a release does

1. Each push to `master` updates (or opens) a release PR with the version bump and
   `CHANGELOG.md`.
2. Merging it tags `vX.Y.Z` and creates the GitHub release with the changelog as notes.
3. The workflow then builds `neomaster` for the BM5 (i686, in a Debian bookworm container) and
   attaches `neomaster-vX.Y.Z-i686` and its `.sha256` to the release.
4. If the tag has `.github/workflows/image.yml`, it starts the USB image build for the tag.

The release PR is opened with the workflow's own token, so GitHub doesn't run the `Rust` CI
workflow on it. If that's wanted, add a fine-grained PAT (contents + pull requests write) as a
secret and pass it as `token:` to the release-please step.

The repository setting "Allow GitHub Actions to create and approve pull requests"
(Settings, Actions, General) must be on for release-please to open its PR.
