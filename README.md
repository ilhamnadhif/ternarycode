<p align="center">
  <img src="assets/icon_256.png" width="112" alt="TernaryCode icon">
</p>

<h1 align="center">TernaryCode</h1>

<p align="center">
  <b>One native workspace for all your projects and AI coding agents.</b><br>
  Terminals first, every agent's status at a glance, one Inbox for what waits for you, multi-account failover with real 5-hour &amp; weekly limits, a browser your agents can drive, and a phone companion — written in Rust for macOS, Windows, and Linux.
</p>

<p align="center">
  <a href="https://github.com/ilhamnadhif/ternarycode/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/ilhamnadhif/ternarycode?label=release&color=1f5fbf"></a>
  <a href="https://github.com/ilhamnadhif/ternarycode/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/ilhamnadhif/ternarycode/ci.yml?label=CI"></a>
  <img alt="Platforms" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-native-555">
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-555"></a>
</p>

<p align="center">
  <a href="https://ilhamnadhif.github.io/ternarycode/"><b>Website</b></a> ·
  <a href="#install">Install</a> ·
  <a href="#features">Features</a> ·
  <a href="#keyboard-shortcuts">Shortcuts</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#build-from-source">Build</a> ·
  <a href="README.id.md">Bahasa Indonesia</a>
</p>

![Claude Code asks to run a command in storefront: the pane is ringed in amber, a notice offers Reject and Approve, and the sidebar, Inbox and status bar all count it](docs/screenshots/focus.png)

Running **Claude Code**, **Codex**, **Devin CLI**, **Antigravity CLI (`agy`)**, or **OpenCode** across several projects usually means scattered terminal windows, logging out and in again when an account hits its limit, and guessing which agent is waiting for you. TernaryCode puts every project, session, account and page in one fast native app.

No Electron, no cloud middleman: it launches in ~0.2 s, idles at 0% CPU, and keeps every credential on your machine.

## Highlights

- **Terminals are the stage.** Tabs and split panes per project; every pane says what runs there, its status, how long, and which account. Changes, Files, History and the Browser open in one panel beside them (`⇧⌘L`, `⇧⌘E` to fill the window).
- **Know which agent needs you.** Hook-backed *Needs input*, *Running*, *Done* and *Failed*; a question shows as a notice with **Approve ↵** right in the pane. The **Inbox** lists everything that waits, `⌘J` jumps to the next one.
- **Every project at once.** The **Overview** (`⌘0`) shows each project's live terminal (and its page) in tiles; type into any of them.
- **Accounts without the logout dance.** Several Claude Code and Codex accounts with isolated logins, real server-reported 5-hour and weekly usage, and one-click (or automatic) failover that resumes the same conversation on the next account.
- **A browser your agents can drive** — WebKit, WebView2 or WebKitGTK — while you watch, plus PDF, Word, PowerPoint, Excel, CSV and images in place.
- **Review and ship.** Diffs per run, branch or commit, a commit draft based on selected files, and Commit & Push / pull request in one button. Worktrees give each agent its own branch.
- **Your phone** follows the agents over your Wi-Fi: live output, every question an agent asks as a card with buttons, follow-ups, account switches.

## Install

Download from the [latest release](https://github.com/ilhamnadhif/ternarycode/releases/latest):

| System | File |
| --- | --- |
| macOS 12+ (Apple Silicon and Intel) | the installer below, or `TernaryCode-<version>.dmg` |
| Windows 10 (1809)+, x64 | `…-windows-x64-setup.exe`, or the portable `…-windows-x64.zip` |
| Debian, Ubuntu, Mint | `…-linux-amd64.deb` (`-arm64.deb` on ARM) |
| Fedora, RHEL, openSUSE | `…-linux-x86_64.rpm` (`-aarch64.rpm`) |
| Any Linux | `…-linux-x86_64.AppImage` or `.tar.gz` (`-aarch64` on ARM) |

**macOS**, in Terminal:

```sh
curl -fsSL https://raw.githubusercontent.com/ilhamnadhif/ternarycode/main/scripts/install.sh | bash
```

It checks the download's SHA-256 and signature and installs into `/Applications`.

> [!IMPORTANT]
> The builds are not notarized or code-signed yet. On macOS, a `.dmg` downloaded with a browser is
> blocked: use the installer above, or **System Settings → Privacy & Security → Open Anyway**. On
> Windows, SmartScreen asks once: **More info → Run anyway**.

On Linux, TernaryCode needs OpenGL (a software renderer is fine) and glibc 2.28+; the Browser needs WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`).

TernaryCode updates itself (the `.deb`, `.rpm`, and portable `.zip` through a new package).

## Quick start

1. **Add a project**: **+** in the sidebar, drop a folder on the window, or run `ternarycode .` in any terminal.
2. **Run an agent** (`⇧⌘A`): Claude Code, Codex, Devin CLI, Antigravity CLI or OpenCode, in a new tab, this tab, or a new worktree — or resume one of its earlier sessions.
3. **Answer it where it asks**: Approve or Reject in the pane, or `⌘J` to the next agent that waits. Everything waiting is in the **Inbox**.
4. **Add your other accounts** (optional): **Settings → Accounts → Add account**, sign in once per account, drag to set the failover order.

## Features

### Parallel terminal sessions

**Delegate only in trusted projects.** Child sessions automatically request full access, including commands, file changes and browser navigation without confirmation. Codex workers run without their sandbox. This does not change the main session's permissions.

Check `agent_providers` for installed CLIs, profile scope and worker settings. Before launching, use `agent_models` to compare CLI commands, MCP configuration, model tool support and reasoning levels with the task. Unknown support is not a successful tool test. OpenCode reports provider failures to the parent instead of treating idle as success. Workers can ask for clarification with `agent_ask`; the parent sees questions in `agent_status` and replies with `agent_answer` without switching tabs.

Ask your main agent: **“Use TernaryCode `agent_spawn` to make three videos in three Claude Code sessions, Sonnet with high effort. Give each its own output folder. Watch for limits and report the results.”** Each child is a real terminal under its parent in the sidebar. Click to open it, or right-click to go back to its parent or close it. They share the working directory, not separate worktrees.

Use **Run agent → Model** or `agent_models` to find the provider's model IDs. Omit the prompt in `agent_spawn` to open a blank session. The parent can monitor with `agent_status`, send follow-ups with `agent_send`, show a terminal with `agent_focus` and close it with `agent_close`. Children return results with `agent_report`. The hierarchy survives restart; TernaryCode offers to resume a worker when its exact conversation ID is known. [Tool examples, supported CLIs and limits](docs/terminal-agents.md).

**Devin CLI** uses your local login. In **Settings → Agents**, MCP only registers the pane-scoped server in Devin's user `mcp_config.json`; Install also adds status hooks. Use `/usage` in Devin for credits and ACUs.

### The workspace

![Changes beside the terminals: the files this run touched, a hunk diff, and a commit draft based on selected files](docs/screenshots/changes.png)

- **Sidebar**: Search (`⌘K` searches everything), Inbox, Overview, then your projects in the order you choose (`⌥⌘↑` / `⌥⌘↓`, `⌘1`–`⌘9`). The selected project opens its sessions and worktrees.
- **Panes** show the agent, status, timer and account. Questions and completions appear in the sidebar and Inbox without resizing the terminal. Usage limits, errors and resume controls stay in the pane.
- **The right panel**: **Changes** (this run, the branch, the last commit), **Files** (tree and editor with language servers), **History** (commits, pull requests, fetch), **Browser**. `⇧⌘E` fills the window; `⌥⌘Z` (Zen) shows only the terminals.
- **Command palette** (`⌘K`): projects, sessions (live and resumable), files, output of every pane, and every command.

### From terminal to editor

- Hover over a path for an image or code preview. `Cmd+click` opens it; `Cmd+Option+click` opens it beside the terminal. Use `Ctrl` and `Alt` on Windows and Linux. Right-click for more actions; hold Shift when a terminal application captures the mouse.
- Try `src/app.rs:120:15`, `src/app.rs#L120-L145` or `[Preview](assets/hero banner.png)`. Quote paths with spaces inside prose. In the image viewer choose **Set before**, switch images, then **Compare**.
- Use `Shift+F12` for usages, `F12` for a definition, `Option+F12` (`Alt+F12`) for a peek. Click a reference count or right-click for incoming and outgoing calls. **Text matches** are names, not semantic references. On-demand servers start when you invoke a language command.
- **Split Editor** shows two files side by side. Click either pane to edit it. Each file keeps its cursor and undo history. Use **Fold code** and **Git Blame** while editing. Expand incoming or outgoing calls to follow the next level.
- **Analyze impact…** summarizes references, test files and known errors. **Delegate to agent…** opens a task form. Choose the provider, account, model and optional effort level. Review the prompt before starting a child terminal.
- **Local History** stores previous file contents in `local-history.json` in the app data folder. It keeps up to 48 versions or 4 MiB across all projects, with a 512 KiB limit per version. Unsaved drafts stay in memory. **Restore to editor** loads a version into the buffer. Save to write it to disk or use **Clear file history** to remove that file’s snapshots.
- `Alt+Shift+L` edits all occurrences and `Esc` stops. Read-only SQLite previews require `sqlite3` and display up to 100 rows per table.

### Inbox and Overview

![The Inbox: everything that waits for you, with the agent's question, the last lines of its terminal, and Approve, Reject, Open pane](docs/screenshots/inbox.png)

![The Overview: every project's live terminal side by side](docs/screenshots/overview.png)

### Accounts and usage

![Settings → Accounts: accounts in failover order with their 5-hour and weekly usage, the limit policy, and recent events](docs/screenshots/accounts.png)

- Register several **Claude Code** and **Codex** accounts; each keeps its own login folder (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`).
- In **Settings → Accounts**, choose a provider tab to see and reorder its accounts. **All** shows the global failover order. **Add account**, **Switching** and **Activity** stay above the list. With automatic switching enabled, a new provider report showing 100% usage and a future reset can switch the focused agent once it is idle and its input is empty. The app tries the same provider first.
- The top bar shows both 5-hour and weekly usage for the active account when available. Plans with other periods keep their own labels. For multiple model groups, each period shows its highest usage percentage. Click for the breakdown and reset times.
- **Resume on** opens the same Claude Code or Codex session under another account with that provider. Missing or conflicting history pauses the switch to protect both copies. The resumed CLI may wait for your next instruction.
- **Hand off to** starts a new session with another provider. Under **Switching**, **Fall back to another provider** lets the app share the task and recent terminal output in a Markdown file when no other account is ready on the same provider. Antigravity and Devin use the active device login.
- Check **Activity → Recent events** for limit detection, the switch request and whether the target CLI started. A Codex workspace can run out of credits even when both quota windows have capacity.

### Scheduled automations

In **Automations → New automation**, choose the project, agent and account. Open **Model** to search the account's catalog. Pick an effort level when the model lists one. Leave the default for tasks that should follow the CLI settings. Select a model ID and a specific account for repeatable runs.

Live and background runs use the saved selection. With a selected model, automatic failover stays with the same provider. Other accounts may have different access to the model. Use **Save & test run** to check that the CLI accepts it. This runs the task immediately and enables its schedule.

### Browser and documents

![The project's sign-in page in the Browser panel, beside Claude Code asking to run the tests](docs/screenshots/browser.png)

- A native web view your agents drive through MCP tools (navigate, click, type, read, screenshot) while you watch; take over any time.
- **Browser profiles** keep logins apart: a client's Google and GitHub in one, yours in another. Projects follow the Global profile unless they pick their own (the profile chip in the browser's toolbar, or the project's menu); a worktree uses its project's, and agents' pages and sign-in pop-ups use the project's too. Settings → Browser → Profiles (macOS 14 or later, Windows, Linux).
- Preview PDF, Word, PowerPoint, Excel, OpenDocument, RTF, delimited tables and images in Files. Legacy Office and OpenDocument previews focus on text, ZIP archives list their contents, and iWork files use their embedded preview when available. Open in the default app for full fidelity.

### Phone

Turn on **Settings → Phone**, scan the QR code, and follow every agent from your phone on the same Wi-Fi (or your own tunnel): live output, follow-ups and account switches. Whatever Claude Code, Codex or Antigravity CLI asks on its terminal shows on the phone as a card with buttons: a command or an edit to allow (once, always, or no with a note for the agent), a question with choices (one, several, or your own words), a plan to approve or change, a folder to trust, a menu such as `/model`. TernaryCode reads the question from the agent's screen and types the keys for your answer, and refuses an answer to a question that changed in the meantime. Scroll up past the top of the live output to read further back: the terminal's scrollback, or for Claude Code and Codex (which draw full-screen) their own conversation log. Each phone gets its own revocable token.

## Keyboard shortcuts

On Windows and Linux, `⌘` is `Ctrl+Shift` (`⌥` stays `Alt`), so `Ctrl+C` still reaches the terminal. The command palette (`⌘K`) lists everything.

| macOS | Windows, Linux | |
| --- | --- | --- |
| `⌘K` · `⌘P` | `Ctrl+Shift+K` · `Ctrl+Shift+P` | command palette · switch project |
| `⌘J` · `⇧⌘J` | `Ctrl+Shift+J` · `Ctrl+Alt+J` | next waiting agent · back |
| `⇧⌘A` | `Ctrl+Shift+A` | run an agent |
| `⌘0` | `Ctrl+Shift+0` | Overview |
| `⇧⌘R` · `⌘E` · `⇧⌘B` | `Ctrl+Shift+R` · `Ctrl+Shift+Y` · `Ctrl+Shift+Alt+B` | Changes · Files · Browser |
| `⇧⌘L` · `⇧⌘E` | `Ctrl+Shift+L` · `Ctrl+Alt+E` | show/hide the panel · fill the window |
| `⇧⌘C` | `Ctrl+Shift+Alt+C` | commit, push & pull request |
| `⌘T` · `⌘W` | `Ctrl+Shift+T` · `Ctrl+Shift+W` | new tab · close pane |
| `⌘D` · `⇧⌘D` | `Ctrl+Shift+D` · `Ctrl+Shift+E` | split right · down |
| `⌘F` · `⇧⌘F` | `Ctrl+Shift+F` · `Ctrl+Shift+G` | find · in every pane |
| `⌘B` · `⌥⌘Z` | `Ctrl+Shift+B` · `Ctrl+Alt+Z` | sidebar · Zen |
| `⌘1`–`⌘9` · `⌥⌘↑` `⌥⌘↓` | `Ctrl+Shift+1`–`9` · `Ctrl+Alt+↑` `↓` | project 1–9 · move project |

## Troubleshooting

- **An agent's pane says *Not connected*.** It was started by hand without hooks: click it to connect, use **Run agent**, or install hooks in **Settings → Agents**.
- **Windows: "running scripts is disabled".** Run `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned` once, or install PowerShell 7 (`winget install Microsoft.PowerShell`).
- **Linux: the window stays blank.** Check OpenGL; `LIBGL_ALWAYS_SOFTWARE=1 ternarycode` uses Mesa's software renderer.
- Anything else: [open an issue](https://github.com/ilhamnadhif/ternarycode/issues) with your version, system, and steps.

## Privacy

No cloud account, no telemetry. TernaryCode only checks GitHub for app updates (optional); pull requests go through your own `gh` / `glab`; the phone companion stays on your network (or your own tunnel) with revocable per-device tokens and secrets redacted from what it streams. Settings and account folders live in `~/Library/Application Support/ternarycode` (macOS), `%APPDATA%\ternarycode` (Windows), or `~/.local/share/ternarycode` (Linux).

## Build from source

```sh
cargo build --release       # ternarycode and ternarycode-hook, side by side
./target/release/ternarycode
```

Before a pull request, run: `cargo clippy --locked --workspace --all-targets -- -D warnings` and `cargo test --locked --workspace` (plus `scripts/e2e.sh` on macOS). The code is formatted by hand: please don't run `cargo fmt` over whole files.

Built with [egui](https://github.com/emilk/egui), [alacritty_terminal](https://github.com/alacritty/alacritty), and [wry](https://github.com/tauri-apps/wry). Fonts: Inter and JetBrains Mono (SIL OFL 1.1), Phosphor icons (MIT).

TernaryCode is part of the Ternary family alongside [TernaryGrid](https://github.com/ilhamnadhif/ternarygrid) (SQL), [TernaryWire](https://github.com/ilhamnadhif/ternarywire) (API), and [TernaryShell](https://github.com/ilhamnadhif/ternaryshell) (SSH).

## License

MIT.
