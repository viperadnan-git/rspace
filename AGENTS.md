# AGENTS.md

rspace: native desktop GUI for rclone (Rust 2024, gpui). It runs `rclone rcd`
and drives it over the RC HTTP API.

## Layout
- `crates/app` — binary entry point, logging.
- `crates/core` — domain: on-disk paths, SQLite query cache, settings, sorting.
- `crates/rclone_rc` — rclone detection, `rcd` lifecycle, RC client, operations.
- `crates/ui` — gpui shell: explorer, previews, mounts, sync, transfers.
- `scripts/` — packaging and Linux build deps.

## Project rules
- File operations are defined once in `crates/rclone_rc/src/ops.rs`; context
  menu, command palette, validation and executor derive from it. Add or change
  an operation there, never per call site.
- Anything that decides what data moves or differs (compare, dry-run,
  conflicts) calls the rclone primitive (e.g. `operations/check`) and shows its
  result; never recompute it client-side.
- UI is Zed-like (dense, keyboard-first), hand-built on raw gpui with Zed's
  `crates/ui` as the pattern reference; no gpui-component. gpui and
  `gpui_platform` are pinned `=0.3.0` and bumped together. For API questions,
  read that version's source in `~/.cargo/registry`, not newer docs.
- Context menus are built with `MenuSpec` (`crates/ui/src/components/context_menu.rs`);
  don't port Zed's ContextMenu.
- Colors and layout constants live in `crates/ui/src/theme.rs` ("Graphite",
  WCAG-checked); use them instead of adding new color literals. Text and icons
  use `ACCENT_TEXT`; `ACCENT` is only a fill under white text. Chrome/panels stay
  darker than the canvas, and selection stays neutral gray, not accent-tinted.
- Platform-only imports go inside the `#[cfg(...)]` item that uses them (a
  local `use` or a full path), never at file top, and a test of a gated item
  carries the same `#[cfg(...)]`: local clippy only compiles the host OS, so
  either mistake passes here and fails CI on the other platforms.
- New SVG icons go in `crates/ui/assets/icons/` (Lucide stroke style, 24×24,
  `stroke="currentColor"`) and must be listed in the `icons!` macro in
  `crates/ui/src/bootstrap.rs`; otherwise they render blank.

## Checks
CI gates on these; run them before calling work done:
- `cargo fmt --check`
- `cargo clippy --workspace --all-targets --locked -- -D warnings`
- `cargo test --workspace --locked`
- Needs a local rclone: `cargo test -p rspace-rclone-rc --locked -- --ignored`

Don't launch the app or take screenshots; the maintainer tests the UI manually.

## Commits
- Use Conventional Commits (`type(scope): subject`).
- Subject line well under 50 chars; imperative mood, no trailing period.
- Body optional — add only when the *why* is non-obvious.
- One change per commit or PR; PRs are squash-merged under their title.
- `feat`, `fix` and `perf` subjects become the release notes: use them only for
  what users notice, in their words. Mark breaking changes with `!`.

## Comments
- No narrative or restating-the-code comments.
- Comment only where intent is non-obvious; cite a reference (link/issue) when relevant.

## Engineering
- Simple yet robust ("German engineering"): no over-engineering, no abstraction
  without a present caller, no speculative generality. Solve the real problem
  fully, then stop.

## Fixes
- No patch/band-aid fixes: fix the root cause at its source, even when that
  touches many files.
- If a proper fix needs a large refactor or design change, stop and propose a brief plan first, then apply the root fix on approval.

## Naming & Structure
- Follow Rust idiomatic naming (RFC 430):
  - `snake_case` — variables, functions, modules, files.
  - `CamelCase` — types, traits, enum variants.
  - `SCREAMING_SNAKE_CASE` — constants, statics.
- Directory and file names: `snake_case`.
- Lay out the repo per standard Cargo conventions.

## File size
- No file may exceed 800 lines. When one would, split it along a real
  responsibility boundary — not by arbitrary line cuts.
- Split per idiomatic Rust/Cargo module/directory structure, with expressive, intent-revealing file names.
