<p align="center">
  <img src="assets/icon_256.png" width="112" alt="TernaryCode icon">
</p>

<h1 align="center">TernaryCode</h1>

<p align="center">
  <b>One native workspace for all your projects and AI coding agents.</b><br>
  Native AI chats, regular shell tabs, every agent's status at a glance, multi-account failover with real 5-hour &amp; weekly limits, a browser your agents can drive, and a phone companion — written in Rust for macOS, Windows, and Linux.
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

![Claude Code asks to run a command in storefront: the native chat shows the request with Reject and Approve, while the sidebar shows it needs attention](docs/screenshots/focus.png)

Running **Claude Code**, **Codex**, or **Antigravity CLI (`agy`)** across several projects usually means scattered terminal windows, logging out and in again when an account hits its limit, and guessing which agent is waiting for you. TernaryCode puts every project, session, account and page in one fast native app.

No Electron, no cloud middleman: it launches in ~0.2 s, idles at 0% CPU, and keeps every credential on your machine.

## Highlights

- **Native chat and shell tabs.** Each AI conversation opens in chat, including child sessions and live AI automations. Use **+** to open a regular shell. Changes, Files, History and the Browser open in one panel beside them (`⇧⌘L`, `⇧⌘E` to fill the window).
- **Know which agent needs you.** The sidebar shows which chats are running, waiting, done or failed. Press `⌘J` to jump to a waiting session.
- **Accounts without the logout dance.** Several Claude Code and Codex accounts with isolated logins, real server-reported 5-hour and weekly usage, and one-click (or automatic) failover that resumes the same conversation on the next account.
- **A browser your agents can drive** — WebKit, WebView2 or WebKitGTK — while you watch, plus PDF, Word, PowerPoint, Excel, CSV and images in place.
- **Review and ship.** Diffs per run, branch or commit, a commit draft based on selected files, and Commit & Push / pull request in one button. Worktrees give each agent its own branch.
- **Your phone** follows native agent chats over your Wi-Fi: live conversation, questions as cards with buttons, follow-ups and account switches.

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

1. **Add a project**: **+** in the sidebar, drop a folder on the window, or run `ternarycode .` in any terminal. Projects without tabs show **Run agent**, **Open terminal** and **Recent sessions**. Close the last tab to return here. A terminal keeps its icon when you start an agent CLI manually.
2. **Run an agent** (`⇧⌘A`). Choose Claude Code, Codex, Antigravity, OpenCode or GitHub Copilot in the chat composer. Changing providers keeps your tab, messages and draft. Each provider starts its own session. The next message includes recent context unless you dismiss the handoff banner. OpenCode and Copilot use their own CLI sign-in. Open **Sessions** to resume a conversation.
3. **Answer it where it asks**: Approve or Reject in the pane, or `⌘J` to the next agent that waits.
4. **Add your other accounts** (optional): **Settings → Accounts → Add account**, sign in once per account, drag to set the failover order.

To work in a separate folder, right-click a Git project and choose **New Worktree…**. Enter a **Name**, select the branch under **From**, then click **Create worktree**. Choose your agent in the chat composer.

## Features

### Parallel chat sessions

**Delegate only in trusted projects.** In automatic mode, read-only Codex audits see the current files. Write-capable tasks in Git get separate worktrees at committed HEAD. Outside Git, writers share the folder and run in sequence. Check each workspace in **Agents** and review changes before merging. Children inherit permission restrictions. Child chats are read-only. Send follow-ups and decisions through the main agent. [Workflows and budgets](docs/terminal-agents.md#isolated-assignments-and-workflows).

Select a task in **Agents** and use the arrows to move between reports. The task summary stays visible as you scroll through the activity. Set concurrency, daily cost limits and recovery in **Settings → General → Delegated agents**. Recovery also requires each task to opt in. [Preview a workflow](docs/terminal-agents.md#preview-and-templates) before launching or [test the combined commit](docs/terminal-agents.md#test-and-merge) before merging trusted changes.

Check `agent_providers` for installed CLIs, profile scope and worker settings. Before launching, use `agent_models` to compare CLI commands, MCP configuration, model tool support and reasoning levels with the task. Unknown support is not a successful tool test. Workers can ask for clarification with `agent_ask`; the parent sees questions in `agent_status` and replies with `agent_answer` without switching tabs.

Ask your main agent: **“Use TernaryCode `agent_spawn` to make three videos in three Claude Code sessions, Sonnet with high effort. Give each its own output folder. Watch for limits and report the results.”**

Main chats can use provider workflows automatically when the CLI and account support them, including Ultracode in Claude Code. While provider tasks are active, new TernaryCode assignments must wait. **Agents** shows the workflow and the individual tasks Claude reports. A workflow summary alone gives no reliable count of agents. [Delegation settings and limits](docs/terminal-agents.md#who-manages-delegation)

In native chats, delegated work and reported provider subagents appear alongside the request in the main conversation. Open a delegated task to inspect progress on desktop or mobile. Ask the main agent to pause or resume queued work. The parent handles questions it can answer from the conversation and asks you for missing decisions. Managed native tasks run without their own approval cards. If a provider requires extra permission, the parent receives a failure report. Select the task in **Agents** to copy its worktree path and review the files before merging.

Ask the main agent to delegate a task. The **Agents** button beside search shows how many agents are running. When none are running, it shows waiting tasks or the total in history. Open the menu to see the breakdown and individual reports. Branches and child sessions cannot start additional TernaryCode subagents. Right-click a main chat and choose **New branch session** to open an editable conversation. Branches are one level deep. Only you can manage its tab and send it messages. Each chat retains up to 64 local notices and 64 recent tasks. On restart, past quota warnings appear collapsed at their original turns. Open **Sessions → Earlier notices** for notices whose original turns are unavailable.

Use the chat model picker or `agent_models` to find the provider's model IDs. Omit the prompt in `agent_spawn` to open a blank session. The parent can monitor with `agent_status`, send follow-ups with `agent_send`, show a chat with `agent_focus` and close it with `agent_close`. Children return results with `agent_report`. The hierarchy survives restart; TernaryCode offers to resume a worker when its exact conversation ID is known. [Tool examples, supported CLIs and limits](docs/terminal-agents.md).

Each main chat can run up to eight managed tasks at once. Completed reports stay in **Agents** and take no slots. The app-wide default is eight. Adjust it in **Settings → General → Delegated agents → Parallel tasks**.

Select **Edit** on a queued prompt to change text, images or files in the main composer. Saving keeps the queue order. Cancelling preserves the original. Both return you to your draft.

### The workspace

![Changes beside the work panes: the files this run touched, a hunk diff, and a commit draft based on selected files](docs/screenshots/changes.png)

- **Sidebar**: Search (`⌘K` searches everything), Automations, then your projects in the order you choose (`⌥⌘↑` / `⌥⌘↓`, `⌘1`–`⌘9`). The selected project opens its sessions and worktrees.
- **Active** shows counts for running sessions, unread results, requests for input and failures. Select a count to jump to the only match or pick from a list sorted by recency. Project folders keep their order within each group.
- **Panes** show the agent, status, timer and account. Questions and completions appear in the sidebar. Usage limits, errors and resume controls stay in the chat.
- **The right panel**: **Changes** (this run, the branch, the last commit), **Files** (tree and editor with language servers), **History** (commits, pull requests, fetch), **Browser**. `⇧⌘E` fills the window; `⌥⌘Z` (Zen) focuses the work area.
- **Command palette** (`⌘K`): projects, sessions (live and resumable), files, output of every pane, and every command.

### From terminal to editor

- Hover over a path for an image or code preview. `Cmd+click` opens it; `Cmd+Option+click` opens it beside the terminal. Use `Ctrl` and `Alt` on Windows and Linux. Right-click for more actions; hold Shift when a terminal application captures the mouse.
- Try `src/app.rs:120:15`, `src/app.rs#L120-L145` or `[Preview](assets/hero banner.png)`. Quote paths with spaces inside prose. In the image viewer choose **Set before**, switch images, then **Compare**.
- Use `Shift+F12` for usages, `F12` for a definition, `Option+F12` (`Alt+F12`) for a peek. Click a reference count or right-click for incoming and outgoing calls. **Text matches** are names, not semantic references. On-demand servers start when you invoke a language command.
- **Split Editor** shows two files side by side. Click either pane to edit it. Each file keeps its cursor and undo history. Use **Fold code** and **Git Blame** while editing. Expand incoming or outgoing calls to follow the next level.
- **Analyze impact…** summarizes references, test files and known errors locally. It does not start an agent.
- **Local History** stores previous file contents in `local-history.json` in the app data folder. It keeps up to 48 versions or 4 MiB across all projects, with a 512 KiB limit per version. Unsaved drafts stay in memory. **Restore to editor** loads a version into the buffer. Save to write it to disk or use **Clear file history** to remove that file’s snapshots.
- `Alt+Shift+L` edits all occurrences and `Esc` stops. Read-only SQLite previews require `sqlite3` and display up to 100 rows per table.

### Review and usage

Open **History → CI/CD** to monitor GitHub Actions or GitLab pipelines. On macOS with Homebrew, choose **Install gh** or **Install glab** if needed. Other setups offer an installation guide. Choose **Sign in to GitHub** or **Sign in to GitLab** for your repository host. Complete the CLI prompts in the new terminal and approve the login with your provider. History refreshes when the command finishes. Use **Check again** if you signed in elsewhere. Select one of the 30 latest runs to inspect up to 500 jobs and open a job log on the forge. The view is read-only. While visible it refreshes every 12 seconds during active work and every minute otherwise.

Mark the current file reviewed with the check-circle in the diff header. Marks belong to the current comparison and reset on reload. Click a line to add a note. Copy all notes with their file names, line numbers and snippets, or send them to an active agent. An open PR with comments also offers **Copy review prompt**.

**Settings → Analytics** groups delegated turns by local day and provider for up to 30 days. The success rate counts completed reports among settled turns. A retry counts once when it settles. A plus sign after a cost means some tokens are unpriced. Configure an estimate per million tokens in General for future tasks. Check your provider’s statement for the actual charges.

### Accounts and usage

In a Codex or Claude Code account, **Protect API key** saves a key to the system keyring. You can also paste a 1Password reference such as `op://Private/Service/API key` with the 1Password CLI installed and signed in. The reference stays in settings. Only a native chat resolves it at launch. The provider process receives the key in its environment. Use trusted presets only. Terminal commands and automations do not resolve these references. Existing plain keys remain unchanged until you enable protection and save. Extra environment variables remain plain text.

![Settings → Accounts: accounts in failover order with their 5-hour and weekly usage, the limit policy, and recent events](docs/screenshots/accounts.png)

- Register several **Claude Code** and **Codex** accounts; each keeps its own login folder (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`).
- In **Settings → Accounts**, choose a provider tab to see and reorder its accounts. **All** shows the global failover order. **Add account**, **Switching** and **Activity** stay above the list. With automatic switching enabled, a new provider report showing 100% usage and a future reset can switch the focused agent once it is idle and its input is empty. The app tries the same provider first.
- The top bar shows both 5-hour and weekly usage for the active account when available. Plans with other periods keep their own labels. For multiple model groups, each period shows its highest usage percentage. Click for the breakdown and reset times.
- **Resume on** opens the same Claude Code or Codex conversation under another account with that provider. Missing or conflicting history pauses the switch to protect both copies. The resumed chat may wait for your next instruction.
- **Hand off to** starts a new chat with another provider. Under **Switching**, **Fall back to another provider** lets the app share the task and recent conversation history in a Markdown file when no other account is ready on the same provider. Antigravity uses the active device login.
- Check **Activity → Recent events** for limit detection, the switch request and whether the target chat started. A Codex workspace can run out of credits even when both quota windows have capacity.

### Scheduled automations

In **Automations → New automation**, choose the project, agent and account. Open **Model** to search the account's catalog. Pick an effort level when the model lists one. Leave the default for tasks that should follow the CLI settings. Select a model ID and a specific account for repeatable runs.

Live and background runs use the saved selection. With a selected model, automatic failover stays with the same provider. Other accounts may have different access to the model. Use **Save & test run** to check that the CLI accepts it. This runs the task once. A new schedule stays paused until you enable it.

### Browser and documents

![The project's sign-in page in the Browser panel, beside a Claude Code chat asking to run the tests](docs/screenshots/browser.png)

- Web links in chat, the terminal and the web companion open in the project's **Browser** panel on the desktop. The browser setting for shell programs only applies to requests made by those programs.
- A native web view your agents drive through MCP tools (navigate, click, type, read, screenshot) while you watch; take over any time.
- **Browser profiles** keep logins apart: a client's Google and GitHub in one, yours in another. Projects follow the Global profile unless they pick their own (the profile chip in the browser's toolbar, or the project's menu); a worktree uses its project's, and agents' pages and sign-in pop-ups use the project's too. Settings → Browser → Profiles (macOS 14 or later, Windows, Linux).
- Jupyter notebooks (`.ipynb`, up to 8 MiB) open as cells. Click code or double-click Markdown to edit, press **Esc** to render it and **Ctrl/⌘ S** to save. Add, move, duplicate, convert or delete cells, undo and redo edits, search the cells, fold sections and inspect saved text, PNG and JPEG outputs. Editing a cell keeps its previous output until you explicitly clear it or run it again.
- **Shift+Enter** runs the selected Python cell. **Run all** stops on the first error. Each tab uses a local Python 3 process that keeps its variables until you stop it or close the tab. Opening a file never runs code. Confirm only trusted code, which can access your files and network. This local interpreter does not provide Colab cloud runtimes, notebook magics or interactive widgets.
- Preview PDF, Word, PowerPoint, Excel, OpenDocument, RTF, delimited tables and images in Files. Legacy Office and OpenDocument previews focus on text, ZIP archives list their contents, and iWork files use their embedded preview when available. Open in the default app for full fidelity.
- Choose **Fit page** or **Fit width** in a PDF, **Fit slide** in a deck, **Full width** in a text document, **Fit columns** in a spreadsheet, or **1:1** for an image. Fit columns keeps the scale at 67% or above. Scroll across very wide tables. In documents, code and structured previews, click the zoom percentage to return to 100%.

### Phone

Turn on **Settings → Phone**, scan the QR code, and follow native agent chats from your phone on the same Wi-Fi (or your own tunnel): live conversation, follow-ups and account switches. Questions, permission requests and plans appear as interactive cards. TernaryCode checks that a request is still current before applying your answer. Each phone gets its own revocable token.

After updating TernaryCode on your computer, reload Companion on your phone. Open **Projects** to find a session by status or **Settings → Accounts** to check quotas. In **Live**, choose a provider, account, model, effort and permissions. Open **Agents** in the main chat to follow delegated work and read reports.

Use **Queue** to edit a follow-up and its attachments. When the provider supports **Steer**, you can send it to the running turn instead. Tap a shared image or file to preview it, or use the download button to save it on your phone. Supported downloads are limited to 12 MiB per file.

**Paired devices can see and edit unsent chat text.** Drafts sync by session, including after a reconnect. If both sides changed the text, review the two versions before choosing one. Attachments stay on the device where you picked them until you send. Shell input and read-only branches are excluded. Only pair trusted devices.

## Keyboard shortcuts

On Windows and Linux, `⌘` is `Ctrl+Shift` (`⌥` stays `Alt`). `Ctrl+C` remains available to shell commands. The command palette (`⌘K`) lists everything.

| macOS | Windows, Linux | |
| --- | --- | --- |
| `⌘K` · `⌘P` | `Ctrl+Shift+K` · `Ctrl+Shift+P` | command palette · switch project |
| `⌘J` · `⇧⌘J` | `Ctrl+Shift+J` · `Ctrl+Alt+J` | next waiting agent · back |
| `⇧⌘A` | `Ctrl+Shift+A` | run an agent |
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
