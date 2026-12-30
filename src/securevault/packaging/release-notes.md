SecureVault R1 is an offline text editor for local folders. Open a project, search across files, and preview Markdown beside your draft. You can also recover unsaved work after a crash.

**R1 does not encrypt files or recovery drafts.** Anyone with access to those files can read them. Use sample data for beta testing and keep backups. Encrypted vaults are planned for R2.

## Choose a download

- **macOS on Apple silicon:** Open the DMG. The app uses an ad hoc signature, not Apple Developer ID or notarization. Gatekeeper may block it.
- **Windows x64:** Extract the entire ZIP. The executable has no publisher signature. SmartScreen may warn or block it.
- **Linux x64:** Make the AppImage executable with `chmod +x`. File dialogs need a working desktop portal. If FUSE is unavailable, use `--appimage-extract-and-run`.

For the official one-time bridge installation, obtain a signed offline bundle directory containing `feed.json` and the matching artifact. Close R1 normally, retain the bundle for recovery, and run the downloaded binary with `--install-update BUNDLE_DIR` (from the mounted DMG, extracted ZIP, or downloaded AppImage). This may require Terminal or PowerShell once, but no administrator rights or toolchain. Do not drag or extract over an installed app. An older installation must match an approved signed bootstrap baseline; missing metadata or an unknown baseline blocks replacement.

Managed locations are `~/Applications/SecureVault.app`, `%LOCALAPPDATA%\Programs\SecureVault\`, and `~/.local/opt/securevault/SecureVault.AppImage`. Shared and package-manager installations cannot be updated in place. After the bridge, use Settings → About → Install from file for offline bundles. Automatic updates are off by default and connect to GitHub only with consent. R2 is not included in this R1 release.

Inventory JSON sidecars describe the final signed payload and package identity. They are not signatures. A draft package alone is not a signed offline bundle. Never bypass signature or expiry checks; obtain refreshed signed metadata if necessary. The first bridge still relies on the official download channel, with the beta OS-signing limitations above.

If an interrupted update opens the recovery window, choose Retry to hand recovery to the local helper after the window closes. Documents are not converted or rolled back. If recovery cannot complete, or the installed executable cannot start, run the installer from the retained offline bundle instead.

Compare the downloaded file's SHA-256 digest with its entry in `SHA256SUMS`. Use `shasum -a 256` on macOS, `Get-FileHash` in PowerShell or `sha256sum` on Linux. A matching digest checks the download, not the publisher's identity.

The source archives for this tag include the Cargo lockfile and packaging instructions in `.github/workflows/release.yml` and `src/securevault/packaging/`. SecureVault is licensed under GPL-3.0-or-later. The Linux package includes the [AppImage runtime](https://github.com/AppImage/type2-runtime/tree/20251108). See the license and third-party notices inside each package.

`LICENSE.Tree-sitter-0.24.7` preserves the MIT notice for the generated SQL parser's bundled Tree-sitter headers. The Linux package also includes `LICENSE.libfuse` for the AppImage runtime's libfuse library.

## Maintainer bridge baselines

The first update feed must include reviewed R1 bootstrap baselines for all three supported targets. Prepare a directory containing `bootstrap.json` and the original installed executables (the outer AppImage on Linux). Each JSON array entry contains `version`, `target`, `executable_sha256`, `settings_schema`, `installation_lock_protocol` and the flat executable filename in `artifact`. Only reviewed installations using lock protocol 1 are supported; never invent a baseline by relabeling a new binary.

The maintainer CLI verifies each executable hash when given `manifest --bootstrap-artifacts DIR`. It refuses a publication manifest without baseline coverage for all three targets. For the reviewed publication workflow, attach the flat directory as `bootstrap-baselines.zip` to a reviewed release and supply its tag and independently checked SHA-256 through `bootstrap_tag` and `bootstrap_sha256`. Subsequent feeds preserve the approved baselines; adding a baseline requires the same review.

`UPDATER_NOTICES.txt` supplements, rather than replaces, the platform and upstream notices. Packaging tests and a matching source hash do not close outstanding distribution or corresponding-source obligations.

Please report issues at https://github.com/vocweb/securevault/issues with your OS, the steps you took and what happened. Remove personal paths and private text first.
