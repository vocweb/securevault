SecureVault R1 is an offline text editor for local folders. Open a project, search across files, and preview Markdown beside your draft. You can also recover unsaved work after a crash.

**R1 does not encrypt files or recovery drafts.** Anyone with access to those files can read them. Use sample data for beta testing and keep backups. Encrypted vaults are planned for R2.

## Choose a download

- **macOS on Apple silicon:** Open the DMG and copy SecureVault.app to Applications. The app uses an ad hoc signature, not Apple Developer ID or notarization. Gatekeeper may block it.
- **Windows x64:** Extract the entire ZIP and run SecureVault.exe. The executable has no publisher signature. SmartScreen may warn or block it.
- **Linux x64:** Make the AppImage executable with `chmod +x` and run it from a graphical desktop. File dialogs need a working desktop portal. If FUSE is unavailable, run the AppImage with `--appimage-extract-and-run`.

Compare the downloaded file's SHA-256 digest with its entry in `SHA256SUMS`. Use `shasum -a 256` on macOS, `Get-FileHash` in PowerShell or `sha256sum` on Linux. A matching digest checks the download, not the publisher's identity.

The source archives for this tag include the Cargo lockfile and packaging instructions in `.github/workflows/release.yml` and `src/securevault/packaging/`. SecureVault is licensed under GPL-3.0-or-later. The Linux package includes the [AppImage runtime](https://github.com/AppImage/type2-runtime/tree/20251108). See the license and third-party notices inside each package.

`LICENSE.Tree-sitter-0.24.7` preserves the MIT notice for the generated SQL parser's bundled Tree-sitter headers. The Linux package also includes `LICENSE.libfuse` for the AppImage runtime's libfuse library.

Please report issues at https://github.com/vocweb/securevault/issues with your OS, the steps you took and what happened. Remove personal paths and private text first.
