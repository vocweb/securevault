# <img src="src/securevault/assets/logo/securevault.svg" width="40" alt=""> SecureVault

English · [Tiếng Việt](README.vi.md)

[![Local R1 build passed, not CI](https://img.shields.io/badge/local_R1_build-passed-287745)](#development)
[![Source version 0.1.0-beta.1](https://img.shields.io/badge/source-v0.1.0--beta.1-2563eb)](src/securevault/Cargo.toml)
[![GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-7057a8)](LICENSE)
[![GitHub stars](https://img.shields.io/github/stars/vocweb/securevault?style=flat)](https://github.com/vocweb/securevault)
[![Download from GitHub Releases](https://img.shields.io/badge/Download-GitHub_Releases-2563eb)](https://github.com/vocweb/securevault/releases)

SecureVault is an offline desktop editor for people who keep notes and code in local folders. Open a folder you already use, search across files, and preview Markdown as you type. You don't need an account or an internet connection to edit.

> **R1 does not encrypt files or recovery drafts.** Anyone who can read them on disk can see their contents.

## Downloads

Check [GitHub Releases](https://github.com/vocweb/securevault/releases) for published builds. For the R1 beta, look for the Apple silicon DMG, Windows x64 ZIP or Linux x64 AppImage. If no packages are listed, [build from source](#build-and-run).

The beta has no Apple notarization or Windows publisher signature. Your OS may block it. Compare the file's SHA-256 hash with `SHA256SUMS` in the same release before opening it.

![SecureVault on macOS with a file tree, Markdown source and a live preview of a checklist, exposure table and Rust code](securevault-preview.png)

## What you can do

- Open the same file in two panes and edit either view.
- Find and replace text across a folder, including regular expression matches.
- Preview unsaved Markdown beside the source. The preview reads local images and skips remote ones.
- Recover drafts after a crash and review them before saving over the original files.
- Switch between English and Vietnamese, customize shortcuts, or import a Zed theme from a local JSON file.

## Build and run

Install Git and [rustup](https://rustup.rs/). The project pins [Rust 1.100.1](src/securevault/rust-toolchain.toml). You also need a graphical desktop and the native tools for your platform:

| Platform tested locally | Build tools and desktop requirements |
| --- | --- |
| macOS on Apple silicon | Xcode with the macOS SDK and Metal tools. |
| Windows x64 | Visual Studio Build Tools with Desktop development with C++ (MSVC) and the Windows SDK. |
| Ubuntu x64 under WSLg | A C/C++ toolchain, `pkg-config`, graphics drivers and a working Wayland or X11 session. For file dialogs, use `xdg-desktop-portal` with a backend such as `xdg-desktop-portal-gtk`. |

The first build needs internet access to fetch Rust and Cargo dependencies. To try the public development branch, run:

```sh
git clone --branch develop https://github.com/vocweb/securevault.git
cd securevault/src/securevault
cargo run --locked -- Cargo.toml
```

The screenshot and feature list describe the R1 development build. The public `develop` branch may lag behind it. If you already have this checkout, run the Cargo commands from `src/securevault` in your copy.

## Try it

Close the editor between examples. Cargo passes the path after `--` to SecureVault.

```sh
cargo run --locked -- .
```

Open `src/main.rs` with Quick Open. Search the folder for `Workspace` and select a result to jump to its definition or a use site.

```sh
cargo run --locked -- ../../README.md
```

In a checkout containing this README, open Markdown preview and edit a heading. The preview updates before you save. Undo the edit to leave the file unchanged.

| Action | macOS | Windows and Linux |
| --- | --- | --- |
| Quick Open | `Cmd+P` | `Ctrl+P` |
| Search the workspace | `Cmd+Shift+F` | `Ctrl+Shift+F` |
| Preview Markdown | `Cmd+Shift+V` | `Ctrl+Shift+V` |
| Command palette | `Cmd+Shift+P` | `Ctrl+Shift+P` |
| Settings | `Cmd+,` | `Ctrl+,` |

Run `cargo run --locked` without a path to resume your previous session. SecureVault needs no `.env` file or API key. To use two spaces per tab in a folder, put this in `.securevault/settings.json` inside that folder and open the folder in SecureVault:

```json
{
  "tab_size": 2
}
```

## Development

The Rust application runs locally in one desktop process. GPUI Kit renders the editor. The workspace connects tabs and panes to local file operations.

```text
src/securevault/
├── assets/          Icons, translations, themes and language catalog
├── src/
│   ├── main.rs      Desktop entry point
│   ├── ui/          Windows, menus and settings views
│   ├── workspace/   Tabs, navigation, preview and save dialogs
│   ├── local/       File I/O and draft recovery
│   ├── search/      Text search
│   └── settings/    Preferences and key bindings
└── tests/           Document views and file I/O tests
```

From `src/securevault`, add the developer tools if your Rust installation lacks them, then run the checks and build:

```sh
rustup component add rustfmt clippy
cargo fmt --check
cargo clippy --locked --lib --bin securevault -- -D warnings
cargo test --locked --lib --bin securevault --test document_views --test editor_io
cargo build --locked --release --bin securevault
```

Run `target/release/securevault` (`target\release\securevault.exe` on Windows). With the toolchain and dependencies cached, add `--offline` to the Cargo build command. The build badge records a local R1 build, not a live CI result or a signed release.

## Troubleshooting and roadmap

**Cargo reports an unstable library feature.** Run `rustc -V` in `src/securevault`. If the version differs from the pinned toolchain, check that your shell uses rustup's `cargo` and `rustc` rather than a system installation.

**The file picker doesn't appear on Ubuntu.** Check that the desktop portal and its backend are running in your graphical session. You can still open a file by passing its path to the editor.

**Save All stopped midway.** SecureVault stops at the first error or cancellation. Files saved earlier stay saved. Resolve the error or choose a destination, then save the remaining tabs.

**Can I store private files in a vault?** R1 edits ordinary text files and supports up to two panes. R2 is planned to add encrypted local vaults, binary file storage, backup and restore. Encryption would cover only the vault copy, not the original file or an exported copy.

## Contributing and community

Use [GitHub Issues](https://github.com/vocweb/securevault/issues) for bug reports and feature requests. For a bug, include the OS, commit, steps, expected result and what happened. For a feature, describe the task you want to complete. Use invented data and remove personal paths, credentials and private file contents from screenshots and logs.

If you have pull request access, branch from `develop` with a name such as `fix/markdown-preview`. Write commit messages in English, for example `fix(preview): keep the active document in view`. Open a focused PR against `develop` with the issue link, checks you ran and screenshots for visible changes. If GitHub restricts PR creation, discuss the patch in the issue first.

Keep feedback about the work. Treat contributors respectfully, avoid personal attacks and never post someone else's private information.

## License and credits

You may use, modify and redistribute SecureVault under the [GNU GPL version 3](LICENSE) or any later version published by the Free Software Foundation (`GPL-3.0-or-later`). When distributing binaries, follow the GPL's requirements for providing corresponding source and preserving notices.

[@vocweb](https://github.com/vocweb) and the [SecureVault contributors](https://github.com/vocweb/securevault/graphs/contributors) build the editor with [GPUI Kit](https://github.com/longbridge/gpui-kit), [Tree-sitter](https://tree-sitter.github.io/tree-sitter/) and [Lucide](https://lucide.dev/). [Zed](https://github.com/zed-industries/zed) provides a reference for editor behavior. SecureVault uses GPUI Kit's editor, not Zed's editor core.

Third-party components retain their own licenses. See the notices for [dependencies](src/securevault/THIRD_PARTY_NOTICES.txt), [platforms](src/securevault/THIRD_PARTY_NOTICES_PLATFORMS.txt), [grammars](src/securevault/THIRD_PARTY_NOTICES_GRAMMARS.txt), [upstream projects](src/securevault/THIRD_PARTY_NOTICES_UPSTREAM.txt) and [development tools](src/securevault/THIRD_PARTY_NOTICES_DEV.txt).
