# Windows desktop release checks

Use a signed-in Windows desktop, Git, Python 3.9+ as `python.exe`, stable Rust with Clippy,
MSVC, Windows SDK and WebView2. Run sequentially from the repository in PowerShell.
A debug build enables the private data directory and the in-app input driver. Keep the
test windows visible and let a case finish before rebuilding the executable.

```powershell
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --no-fail-fast
cargo build --locked
cargo build --locked -p tc-lsp --bin tc-fake-lsp
python scripts/e2e-windows.py
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/e2e-web.ps1 -Unattended
```

Check the exit code after each command. The Python suite prints its temporary folder and
writes `results.json`, logs, workspace data and screenshots there. Use `--only native-chat`
or another substring to repeat a group. Use `--only failover-` for the 16 synthetic
account and provider transitions, `--only pairing` for a temporary Companion server
with relay disabled, or `--only foreground` on a dedicated desktop. The foreground
case asks Windows to activate its own test window and reports BLOCKED if it cannot.
The pairing client connects over loopback, removes its temporary token file, and
checks the HTTP and event-stream responses before sending arithmetic to PowerShell. The WebView2 suite prints its log location and
accepts `-Only web-basic`, `-Only web-profiles` (all three phases together) and
`-Only automations-win`. Keep logs private. Screenshots can contain account information.
Remove test folders when finished investigating.

The desktop suite launches the real app and hook. Each case creates a Git repository,
private settings, a test keyring and provider home. Protocol fixtures exercise UI and
process integration. The LSP server, team members and ACP automation are stand-ins.
The restore case starts a second process against the first process's saved workspace.
The WebView2 suite serves pages on loopback. Unattended mode skips physical keyboard
injection and live CLI checks. Run the two SendKeys cases (`-Only web-keys` and
`-Only web-focus`) on a dedicated desktop with no other TernaryCode windows open.

## Live providers

```powershell
python scripts/e2e-windows.py --live
python scripts/e2e-windows.py --live --only codex
```

Each invocation sends one potentially billable arithmetic prompt per selected provider
using local CLI logins. The native cases use Run Agent with browser integration enabled and require an idle assistant reply in the correct
chat. OpenCode and Gemini use PowerShell in a terminal pane and must exit successfully
and write the answer. The Gemini test sets workspace trust in the disposable process
environment. A missing CLI, missing test LSP or recognized Claude login failure is
BLOCKED. Any non-pass returns a nonzero exit code. Inspect screenshots and logs to
distinguish an upstream outage from a product failure.

## Audit of 0.3.84 on Windows x64

Base commit `4e1646a`. The workspace uses eframe for desktop UI, tc-core for persisted
state, tc-chat and tc-agent for provider protocols and hooks, and tc-term for ConPTY.
Git, document and language features live in tc-git, tc-doc and tc-lsp. Windows browser
panes use WebView2. No changes were made to macOS or Linux implementations.

| Area | Result | Evidence and limits |
| --- | --- | --- |
| Rust | PASS | Clippy with warnings denied. 621 distinct tests passed, 4 ignored. The single-instance test also prints a nested test result. |
| Windows desktop | PASS | 20 scenarios, 184 checks across runs. Includes native provider switching, restored session and draft, branching, Inbox, approvals, Overview, worker, worktree, terminal output, search, split, hooks, projects, tabs, file operations, edit conflict, LSP, review, CSV, image, settings pages and shell automation. |
| Failover fixtures | PASS | 16 scenarios, 198 checks plus on-disk verification. Includes account changes, cross-provider transfers, blocked transfers, conflicting history, rollback, redaction and draft preservation. |
| Local Companion | PASS | 9 app checks plus an HTTP client. Verified QR display, unauthorized requests, invalid pairing and input, authenticated state, SSE, remote terminal execution and shutdown without a relay. |
| WebView2 and Windows automations | PASS | 18 unattended scenarios across runs, including navigation, dialogs, MCP, popups, tab lifecycle, update dialog, profile persistence, deletion, ACP prompt fidelity and shell quoting. |
| Foreground input and installed CLIs | PASS | SendKeys reached the WebView2 page and opened Find. After focus returned to the terminal, the page kept an empty input. Run Agent opened three native panes. OpenCode stayed running in a terminal and Codex listed the MCP server. |
| Live Codex and Antigravity | PASS | Native chats returned 381 for 174 + 207. |
| Live OpenCode and Gemini | PASS | Terminal replies returned 381. Gemini default returned 503. A retry with GEMINI_MODEL=gemini-3.5-flash-lite passed. |
| Live Claude | BLOCKED | Native chat opened. The CLI requested login and its auth status confirmed no login. |
| macOS Bash harness on Windows | FAIL | Git Bash failed at native chat startup. Stopped that run and exercised the Windows runner separately. |
| Foreground-dependent Inbox | BLOCKED | Automatic read acknowledgement was inconsistent when the app lacked focus. The repeatable case explicitly marks the item seen and checks the queue after both decisions. |
| Other coverage | BLOCKED | No exhaustive parity claim. Physical phone pairing, hosted relay, live quota failover, account changes, installer/uninstaller, applying an update, multiple DPI/GPU environments and full manual interaction coverage remain unverified. |

The regression tests exercise npm launchers next to extensionless Unix scripts, batch
paths and arguments containing spaces, Antigravity usage discovery, and quoted executable
paths during installation checks. Codex Run Agent also rejected multiline configuration when browser tools were enabled. The Windows transport now passes the original arguments to Node for recognized npm shims. The worker scenario previously failed with the path
cut at the first space. The browser suite now stops only its test process and checks the foreground window against the parent PID before SendKeys. An unrelated
installed TernaryCode instance remained running throughout the checks.
