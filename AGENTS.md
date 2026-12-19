# AGENTS.md

## Verify

- `cargo clippy --locked --workspace --all-targets -- -D warnings`
- `cargo test --locked --workspace --no-fail-fast`
- Windows, from macOS (needs `cargo-xwin`):
  `cargo xwin clippy --locked --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings`
- Linux is not cross-checked from macOS (`ring` needs `x86_64-linux-gnu-gcc`); CI builds it.
- `scripts/e2e.sh [name]` (macOS, debug build) runs scenarios whose name contains `name`, for
  example `scripts/e2e.sh smoke`. It opens app windows and uses the system clipboard. The standard
  fixtures use a test keyring and skip live `agy usage` queries. `scripts/e2e.sh team` exercises
  delegation and manual launches with stand-in CLIs. The whole suite takes tens of minutes.

## Conventions

- The code is formatted by hand: do not run `cargo fmt` over whole files.
- UI strings go through `i18n::t` / `i18n::tf`.
- A field added to `Settings` or `Workspace` (`crates/tc-core/src/model.rs`) needs a serde
  default: files written by older versions must keep loading.
- Run Agent opens native chats for Codex, Claude Code and Antigravity. Keep shell commands,
  explicit terminal launches, workers and automations on their PTY paths. Preserve older
  workspace sessions. Run `bash scripts/e2e.sh native-chat` for isolated chat scenarios.
