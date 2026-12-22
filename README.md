<p align="center">
  <img src="crates/app/resources/app-icon.png" alt="rspace" width="128" height="128">
</p>

<h1 align="center">rspace</h1>

<p align="center">
  <a href="https://github.com/viperadnan-git/rspace/releases"><img alt="Release" src="https://img.shields.io/github/v/release/viperadnan-git/rspace?style=flat-square"></a>
  <a href="https://github.com/viperadnan-git/rspace/releases"><img alt="Downloads" src="https://img.shields.io/github/downloads/viperadnan-git/rspace/total?style=flat-square"></a>
  <a href="https://github.com/viperadnan-git/rspace/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/viperadnan-git/rspace/ci.yml?branch=main&style=flat-square&label=ci"></a>
  <img alt="Code size" src="https://img.shields.io/github/languages/code-size/viperadnan-git/rspace?style=flat-square">
  <img alt="Platform" src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey?style=flat-square">
  <img alt="Rust version" src="https://img.shields.io/badge/dynamic/toml?url=https://raw.githubusercontent.com/viperadnan-git/rspace/main/Cargo.toml&query=%24.workspace.package%5B%27rust-version%27%5D&style=flat-square&label=rust&logo=rust&logoColor=white&color=DEA584&prefix=%E2%89%A5">
  <img alt="Powered by rclone" src="https://img.shields.io/badge/powered%20by-rclone-3B7DED?style=flat-square&logo=rclone&logoColor=white">
  <a href="LICENSE"><img alt="License" src="https://img.shields.io/badge/License-GPL--3.0-blue?style=flat-square"></a>
</p>

rspace is a fast, native desktop app for your cloud storage. Connect Drive, S3,
Dropbox, and 70+ more providers, then browse, move, and sync files across all of
them from one window — no command line required. Built on rclone, with a clean
native UI on top.

<p align="center">
  <a href="https://www.youtube.com/watch?v=jQisdXnXKvc"><b>▶ See it in action — 90 seconds</b></a>
</p>

## Features

- **Every remote in one window** — Drive, S3, Dropbox, OneDrive, Backblaze B2,
  Azure, SFTP, WebDAV and the rest of rclone's 70+ backends, side by side.
- **Real transfers** — copies, moves and syncs run in the background with live
  progress, throughput and ETA.
- **Built-in previews** — read documents, code and images without downloading
  them first.
- **Search that reaches into subfolders** — filter a deep tree, then act on the
  results.
- **Compare and sync** — see what differs between two folders and preview a sync
  before anything moves.
- **Mount remotes** — open any remote as a local drive.
- **Drag and drop** — between panes, tabs and remotes, and in from your file
  manager.
- **Encrypted configs** — unlock a password-protected rclone config, optionally
  remembered in the system keychain.
- **Keyboard-driven** — a command palette and shortcuts for every action.
- **rclone stays visible** — daemon status, version and logs are one click away,
  never hidden behind the UI.

## Download

Download the latest build for your platform from the
[**Releases**](https://github.com/viperadnan-git/rspace/releases/latest) page:

- **macOS 12+** — `.dmg` (Apple Silicon or Intel); open it and drag rspace to
  Applications.
- **Windows (x64)** — `.exe` installer (or `.msi`).
- **Linux (x86_64, glibc 2.35+, e.g. Ubuntu 22.04+)** — `.AppImage`
  (`chmod +x` and run) or `.deb`.

rspace drives [rclone](https://rclone.org/install/), so **rclone must be
installed** — it is the only thing rspace needs to run. rspace finds it
automatically and offers to install it if it's missing, and it reads the rclone
config you already have, so configured remotes show up on first launch.

The app is **not notarized** (no paid developer certificates), so each OS shows
a one-time prompt:

- **macOS** — launch rspace once, then **System Settings → Privacy & Security →
  Open Anyway** (or `xattr -dr com.apple.quarantine /Applications/rspace.app`).
- **Windows** — SmartScreen → **More info → Run anyway**.

To uninstall, use **rspace → Uninstall rspace** — it wipes all app data and moves
the app to the Trash. Your rclone config and cloud files are left untouched.

## Screenshots

| | |
| :-: | :-: |
| <img src="https://github.com/user-attachments/assets/7cdbf02a-e1ef-40ec-95e7-6745c5e76b15" alt="Browsing a remote, with 41 configured remotes in the sidebar"> | <img src="https://github.com/user-attachments/assets/93109dca-ec64-43b7-bc03-f8b51a5e16f8" alt="Two copies running in the Tasks dock, with progress, speed and ETA"> |
| Every remote in one window | Transfers, with live speed and ETA |
| <img src="https://github.com/user-attachments/assets/719885b3-8c47-4b33-9d12-368b78ff1549" alt="A source file open in the preview pane"> | <img src="https://github.com/user-attachments/assets/6b1b0def-67a8-401a-945a-b2de74479cfe" alt="Searching for .png across subfolders"> |
| Built-in previews | Search across subfolders |
| <img src="https://github.com/user-attachments/assets/2573c1ad-18bf-43fc-9206-691a41d2169f" alt="The keyboard shortcuts sheet"> | <img src="https://github.com/user-attachments/assets/14de600d-e6c9-447d-91d2-7b4e4b0f97e5" alt="The rclone status popover, showing the connection, version, restart, logs and bandwidth limit"> |
| Keyboard shortcuts for everything | rclone status, logs and bandwidth limit |

## Building from source

Only needed if you're contributing or building yourself — the
[Releases](https://github.com/viperadnan-git/rspace/releases/latest) page has
prebuilt installers.

- **Rust** — current stable (edition 2024; minimum is `rust-version` in
  [`Cargo.toml`](Cargo.toml), shown in the rust badge above).
- **macOS only** — full **Xcode** (not just Command Line Tools) plus the
  **Metal Toolchain**, required to compile gpui's shaders:
  ```sh
  sudo xcode-select -s /Applications/Xcode.app/Contents/Developer
  sudo xcodebuild -license accept
  xcodebuild -downloadComponent MetalToolchain
  ```
- **Linux only** — gpui's system libraries; on Debian/Ubuntu,
  `scripts/linux_deps.sh` installs them.

```sh
cargo build --workspace      # build everything
cargo test --workspace       # run tests
cargo run -p rspace          # launch the app
```

## Layout

Cargo workspace under `crates/`:

- `core` — on-disk paths, SQLite listing cache, settings, sorting, uninstall
- `rclone_rc` — rclone detection, daemon lifecycle, RC API client, file
  operations, mounts and sync
- `ui` — the gpui shell
- `app` — the binary

## Releasing

Pushing a `vX.Y.Z` tag is the release, and the tag must match the workspace
`version` in `Cargo.toml`: the app reports its compiled-in version, so a
mismatch makes the updater offer the same release forever. One command does both
([cargo-release](https://github.com/crate-ci/cargo-release), `cargo install
cargo-release`):

```sh
cargo release patch             # dry run; or minor / major
cargo release patch --execute
```

It bumps the shared workspace version, commits, and pushes the tag. To bump the
version inside an existing commit instead, edit `version` in `Cargo.toml`, run
`cargo check` to update `Cargo.lock`, amend, then tag by hand.

The tag push triggers [`package.yml`](.github/workflows/package.yml): it runs
[`ci.yml`](.github/workflows/ci.yml) at the tagged commit and stops if it fails,
then builds the macOS/Linux/Windows installers with
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager), signs the
auto-update artifacts, and publishes the GitHub Release with `latest.json`.
The release notes, also shown in the app's update dialog, come from the `feat`,
`fix`, `perf` and breaking (`!`) commit subjects since the last tag. Push one
release tag at a time: whichever release publishes last becomes "latest", which
is what installed apps update to.

One-time repo secret:

- `CARGO_PACKAGER_SIGN_PRIVATE_KEY` / `CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD` —
  the updater signing key + password (generated via `cargo packager signer generate`)
  so `package.yml` can sign the auto-update artifacts. The public half is embedded
  in `crates/ui/src/update.rs`; in-app self-update verifies against it.

## License

[GPL-3.0-or-later](LICENSE). rspace is free software — you may use, study,
share, and modify it, but any distributed derivative must also be released
under the GPL; it cannot be taken closed-source. (gpui, which rspace builds on,
is Apache-2.0 — compatible with the GPL.)
