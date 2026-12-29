# Desktop verification · 2026-12-28

The macOS debug desktop used disposable project and settings directories. Live Codex scenarios used a signed-in account, GPT-6 Luna and low effort. They consume real quota. The Python scenarios below run the application and check its state, processes, files, or rendered controls.

## Scenarios

Build the app and hook with `cargo build --locked -p ternarycode -p tc-agent`. Run the scripts with Python 3 on macOS.

| Script in `scripts/` | Checked behavior |
| --- | --- |
| `e2e-project-home.py --light` | A new folder had zero tabs and no running shell. Open terminal started one PTY. The real Codex CLI ran in a temporary CLI home without signing in. Its tab and sidebar showed terminal icons, including after an in-place restart. An additional dark-mode check covered the account icon, split panes, an empty Overview tile and the last tab's close button. |
| `e2e-project-home.py --history PROFILE` | Run agent opened a native Codex chat. A real GPT-6 Luna Low reply survived closing the tab, restart, search and resume. The in-chat Sessions menu showed the same conversation. The initial close shortcut had no focused input. The test now focuses the composer and the remaining checks passed using the existing thread. A separate test reopened a real response-item-only rollout from a fresh app workspace, then compared its ID and reply after a second restart. |
| `e2e-live-menu.py` and `e2e-live-menu.py --light` | Readable inactive branch action in empty and busy sessions. The action creates a new session after a real turn. Both themes passed 16 checks. |
| `e2e-review-copy.py` | A real Git diff, mark and unmark, inline note, clipboard contents, and no dispatch to a plain shell. This replaces the clipboard. No PR was posted. |
| `e2e-profile-keyring.py` | The account editor writes a disposable key to the login Keychain. The settings file contains a reference. Clearing the key removes the entry. |
| `e2e-native-access.py onboarding` and `e2e-native-access.py opencode` | Native Codex and OpenCode startup, picker layout, editable starter prompt and draft preservation. OpenCode was checked through its live ACP session without sending a paid prompt. |
| `e2e-native-access.py no-copilot` and `e2e-native-access.py no-op` | A missing CLI stops the launch with an error. Authenticated 1Password retrieval remains untested. |
| `e2e-native-access.py copilot --reply` | GitHub Copilot CLI 1.0.129 in a temporary npm prefix with an isolated `COPILOT_HOME` passed 10 checks including a live `READY42` reply. ACP exposed the server default without identifying a specific model. |
| `e2e-live-async.py --case answer`, `custom` and `answer-draft` | Reproduced a stuck choice before the fix. After the fix, both a click and a typed answer reached the running turn. In the combined case the original draft text and image stayed in the composer. The default login ran out of credits before the combined test reached the question. That case passed with the active signed-in profile selected via `--profile`. |
| `e2e-live-async.py --case image` and `queue-image` | Codex read the selected project and commit title from the image sent via Steer. Steering from the queue preserved unrelated composer text. Each of the five live Codex tests had one start and one completion in its own session log. |
| `e2e-live-async.py --case custom`, `image --light --narrow` and `queue-image --reopen` | Checked the right-aligned reply with its original question, a direct Steer with a thumbnail in a narrow light window and a queued Steer with an unrelated draft. Each transcript retained the bubble, caption and any image after desktop restart. All three live logs showed one completed turn each. |
| `e2e-live-async.py --case queue-resume --reopen` | Before the fix, two image prompts remained queued after a successful answer. The new build completed four turns in order. Both follow-ups reached Codex exactly once, with two images in total. The separate draft survived restart and the queue was empty. |
| `e2e-live-async.py --case queue-stop --light` | Stop aborted the original turn. One follow-up stayed queued until Resume was clicked, then completed once. Recovery after a quota error was checked by unit tests only. |
| `e2e-live-parent.py --workflow` | A native parent discovers MCP tools and delegates to two read-only workers. Both report the same random code from the test repository. The test checks the dependency, task comparison, read-only child tabs and analytics. Earlier attempts failed when the parent skipped tool calls or misread the catalog. The working prompt names the deferred tools and filters by model ID. |
| `e2e-live-orchestration.py --analytics` | Two settled reports persist across restart. Unpriced usage is labeled explicitly. The test checks both the displayed summary and the saved counts. |
| `e2e-live-orchestration.py --recover` | Termination of the test worker's Codex process triggers one retry. Its successor hits a low USD limit based on an estimated rate. Analytics records one successful and one unsuccessful assignment. |
| `e2e-live-history.py` | Four real turns containing 1,200 input lines in total. The application restored the same thread and last response. Timing was collected separately by reopening this thread. |

## Local measurements

`e2e-session-load.py` opened real PTYs, each printing 3,000 lines. Memory and idle CPU are for the desktop process alone. The UI timing is the time to build a frame, measured across 60 frames. Results can vary with app focus and memory pressure.

| Terminals | Resident MiB | Idle CPU | Frame build p95 |
| ---: | ---: | ---: | ---: |
| 10 | 283.4 | 3.24% | 1.94 ms |
| 25 | 441.1 | 3.27% | 2.69 ms |
| 50 | 706.2 | 4.14% | 2.18 ms |

The first UI script step in a separate endurance run was observed within 2.26 seconds of process launch. The long Codex thread took 174.2 MiB of resident memory on reopen. Across 90 frames per measurement, p95 was 3.08 ms after restore and 2.81 ms during the scroll test.

## Endurance run

The two-hour `e2e-session-load.py --minutes 120` run used a separate copy of the development binary from before the final UI edits. All 50 original shells had distinct PIDs. Immediately after an in-place desktop restart, the active shell still had the same PID. All 120 one-minute checks counted 50 live terminal panes. The final tab count was 50. Resident memory at minutes 30, 60, 90 and 120 was 125.1, 125.2, 118.4 and 77.4 MiB. The process was in the background for much of the run.

The final shell command was visible without Enter because the Python string contained a carriage return that the script parser trimmed. The long run failed this extra assertion. It establishes liveness throughout the two hours but cannot establish PID identity at the last minute. The script now checks the escaped Enter sequence before launching.

A separate run of `e2e-session-load.py --minutes 1` on the final debug build passed with the corrected script. All 50 terminals were live. The last shell had the same PID before restart, immediately after restart and after the one-minute wait.

## Build checks

- Workspace Clippy with warnings denied passed on macOS and for the Windows MSVC target via cargo-xwin.
- The locked workspace suite passed 735 tests with 9 ignored. The ignored native keyring round-trip was also run explicitly and passed.
- Windows runtime, Linux CI and authenticated 1Password access require separate verification. These measurements cover a single machine. No equivalent T3 Code benchmark was run.
