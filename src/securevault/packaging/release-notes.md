SecureVault R1 is an offline text editor for local folders. Open a project, search across files, and preview Markdown beside your draft. You can also recover unsaved work after a crash.

**R1 does not encrypt files or recovery drafts.** Anyone with access to those files can read them. Use sample data for beta testing and keep backups. Encrypted vaults are planned for R2.

## Choose a download

- **macOS on Apple silicon, new installation or separate beta trial:** Open the DMG and run the app from a new location, not over an existing installation. The app uses an ad hoc signature, not Apple Developer ID or notarization. Gatekeeper may block it.
- **Windows x64, portable beta trial:** Extract the entire ZIP into a new directory. The executable has no publisher signature. SmartScreen may warn or block it.
- **Linux x64, portable beta trial:** Keep the downloaded AppImage separate from an existing installation and make it executable with `chmod +x`. File dialogs need a working desktop portal. If FUSE is unavailable, use `--appimage-extract-and-run`.

These downloads are not signed bridge bundles and do not authorize replacing an existing app. Keep OS security protections enabled. If your OS blocks the beta, stop and obtain an approved distribution rather than disabling Gatekeeper, SmartScreen or other system protections.

For the official one-time bridge installation, obtain a signed offline bundle directory containing `feed.json` and the matching artifact. Close R1 normally, retain the bundle for recovery, and run the downloaded binary with `--install-update BUNDLE_DIR` (from the mounted DMG, extracted ZIP, or downloaded AppImage). This may require Terminal or PowerShell once, but no administrator rights or toolchain. Do not drag or extract over an installed app. An older installation must match an approved signed bootstrap baseline; missing metadata or an unknown baseline blocks replacement.

Managed locations are `~/Applications/SecureVault.app`, `%LOCALAPPDATA%\Programs\SecureVault\`, and `~/.local/opt/securevault/SecureVault.AppImage`. Shared and package-manager installations cannot be updated in place. After the bridge, use Settings → About → Install from file for offline bundles. Automatic updates are off by default and connect to GitHub only with consent. R2 is not included in this R1 release.

Inventory JSON sidecars describe the final signed payload and package identity. They are not signatures. A draft package alone is not a signed offline bundle. Never bypass signature or expiry checks; obtain refreshed signed metadata if necessary. The first bridge still relies on the official download channel, with the beta OS-signing limitations above.

If an interrupted update opens the recovery window, choose Retry to hand recovery to the local helper after the window closes. Documents are not converted or rolled back. If recovery cannot complete, or the installed executable cannot start, run the installer from the retained offline bundle instead.

Compare the downloaded file's SHA-256 digest with its entry in `SHA256SUMS`. Use `shasum -a 256` on macOS, `Get-FileHash` in PowerShell or `sha256sum` on Linux. A matching digest checks the download, not the publisher's identity.

Download the **`SecureVault-VERSION-source.tar.gz`** and **`SecureVault-VERSION-source-manifest.json`** assets beside the packages on [the release page](https://github.com/vocweb/securevault/releases). Replace VERSION with the version of this release. The manifest records the exact commit, public source file hashes, local patches, component origins and build/relink material evidence. GitHub's automatic repository archive is not a substitute for these assets. SecureVault is licensed under GPL-3.0-or-later. See the license and third-party notices inside each package.

A draft source snapshot may report `distribution_complete: false` and list missing registry source archives, AppImage runtime/static dependency source, patched libfuse or relink materials. That is preparation, not permission to publish the binary. Public distribution requires the complete material set plus the independent distribution review; technical completeness does not decide Apple SDK/binding rights or other legal questions.

Maintainers create a snapshot with `python3 packaging/source_bundle.py --repo ROOT --sha FULL_COMMIT_SHA --version VERSION --out DIR`. Optional `--materials ROOT/src/securevault/packaging/distribution-materials` reads only files committed at that same SHA. Its `manifest.json` has `schema: 1` and `files` entries with relative `path`, `sha256`, `size`, `component`, `version`, `origin`, `license` and `role`. Registry `source` entries must match the exact Cargo.lock archive checksum and origin. Runtime materials cover AppImage type2-runtime 20251108, libfuse 3.15.0, musl, squashfuse, zstd and zlib, with `source`, `build` and `notices` roles; libfuse additionally requires `patch` and `relink`. SecureVault requires `build` and `binary-source-lineage` instructions/evidence. Each entry refers to an actual nonempty regular file, never an approval boolean. The tool does not fetch dependencies or grant distribution approval.

The SecureVault `binary-source-lineage` material is JSON with `schema: 1`, the current `version`, `source_fingerprint` reported by a source snapshot, `runtime_commit`, `runtime_sha256` and `sources` entries (`component`, `version`, `origin`, `sha256`). The fingerprint excludes only the material directory to avoid a self-reference. Runtime identity must match the pinned AppImage build; libfuse and squashfuse source archives must match its pinned hashes. A snapshot reports only `materials_complete`; the release assembly binds the actual three package/inventory digests and artifact IDs into `release_lineage` before computing technical `distribution_complete`. Neither field substitutes for distribution review.

`LICENSE.Tree-sitter-0.24.7` preserves the MIT notice for the generated SQL parser's bundled Tree-sitter headers. The Linux package also includes `LICENSE.libfuse` for the AppImage runtime's libfuse library.

## Maintainer download releases

Merge a new Cargo beta version into `master` only through the authorized PR flow. The push run checks all three OS, builds one immutable package set and uploads a draft. Release tags and manual dispatches remain draft-only. Do not create a develop draft to reserve the version before merging.

For a pre-merge package trial, manually run SecureVault beta on the intended branch with `preview: true`. This runs CI and produces Actions artifacts only, without creating a release or reserving a tag/version. Preview artifacts expire and are not public download links or master release QA evidence.

Before enabling publication, configure `beta-downloads` with required reviewers, `Prevent self-review`, and exactly one custom deployment policy: branch `master`. Review the final run/SHA/tag, `release-receipt.json`, clean-machine smoke results for all three OS, and corresponding-source/Apple/runtime distribution evidence before approving. The initiator cannot approve; without another reviewer, keep the draft. Technical source metadata is not legal approval.

For infrastructure failures, rerun the original push run. A changed package digest requires fresh QA and approval. Code fixes use a new commit and beta version, including the lockfile; do not move tags or overwrite public assets. If GitHub rejects workflow permissions, artifact access or concurrency settings, stop and keep the draft rather than substituting credentials or bypassing protection. Download approval never publishes an OTA feed or approves a bridge baseline.

## Maintainer bridge baselines

The first update feed must include reviewed R1 bootstrap baselines for all three supported targets. Prepare a directory containing `bootstrap.json` and the original installed executables (the outer AppImage on Linux). Each JSON array entry contains `version`, `target`, `executable_sha256`, `settings_schema`, `installation_lock_protocol` and the flat executable filename in `artifact`. Only reviewed installations using lock protocol 1 are supported; never invent a baseline by relabeling a new binary.

The maintainer CLI verifies each executable hash when given `manifest --bootstrap-artifacts DIR`. It refuses a publication manifest without baseline coverage for all three targets. For the reviewed publication workflow, attach the flat directory as `bootstrap-baselines.zip` to a reviewed release and supply its tag and independently checked SHA-256 through `bootstrap_tag` and `bootstrap_sha256`. Subsequent feeds preserve the approved baselines; adding a baseline requires the same review.

The feed workflow accepts only an already-public prerelease with the exact tag and source SHA. It cannot publish a draft or replace download approval. Native validation and signing preparation have read-only repository credentials; only the final metadata writer can update the feed branch.

`UPDATER_NOTICES.txt` supplements, rather than replaces, the platform and upstream notices. Packaging tests and a matching source hash do not close outstanding distribution or corresponding-source obligations.

Please report issues at https://github.com/vocweb/securevault/issues with your OS, the steps you took and what happened. Remove personal paths and private text first.
