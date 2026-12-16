//! Debug builds: runs `TERNARYCODE_DEV_SCRIPT` steps against the real app (see `devtest.rs` for
//! input injection). Results go to stderr as `DEVTEST PASS|FAIL …`, then `DEVTEST DONE`.
//!
//! Steps (separated by `;;`; the ones with an argument format are explained where they run):
//! - input: `sleep MS`, `key SPEC`, `keys TEXT`, `click NAME`, `mouse down|drag|up NAME[@FX,FY]`,
//!   `scroll NAME[@FX,FY] DY`, `focus-pane N`, `action NAME [ARG]`, `goto PATH LINE COL`,
//!   `open-file PATH[:LINE]`, `close-window`, `clear-line`, `free-editor`, `toast KIND TEXT`,
//!   `shot NAME`, `quit`;
//! - files: `write-file PATH TEXT`, `rm-file PATH`, `expect-file PATH TEXT`,
//!   `expect-not-file PATH TEXT`;
//! - waits (until true, or fail after a while): `wait-screen TEXT`, `wait-status STATUS`,
//!   `wait-queue N`, `wait-toast TEXT`, `wait-editor TEXT`, `wait-conflict`, `wait-review KINDS`,
//!   `wait-snapshot`, `wait-tree|wait-git PATH [LETTER]`, `wait-open PATH [preview|pinned]`, `wait-tabs SPEC`,
//!   `wait-find N`, `wait-caret LINE`, `wait-active NAME`, `wait-diag ERRORS WARNINGS`,
//!   `wait-completion`, `wait-hover`, `wait-signature`, `wait-rename`, `wait-locations N`,
//!   `wait-lsp STATE`, `wait-doc FACTS`;
//! - checks: `expect-project NAME`, `expect-alive N`, `expect-started N`, `expect-fill PANE`,
//!   `remember-rects NAME ...`, `expect-same-rects NAME ...`,
//!   `expect-resizes PANE N`, `expect-width NAME MIN MAX`, `expect-rect NAME`,
//!   `expect-typing PROJECT`, `expect-screen-count TEXT N`, `expect-no-line TEXT`,
//!   `expect-shown NAME`, `expect-hidden NAME`, `expect-dialog open|closed`;
//! - timing and logs: `hook-latency AGENT EVENT STATUS [KIND]`, `hook PANE AGENT EVENT [KIND
//!   [MESSAGE]]`, `echo-latency`, `frames N LABEL`, `resizes LABEL`, `log-mem LABEL`,
//!   `explorer-reads LABEL`, `dump-pane PANE`, `log-review`, `log TEXT`.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use eframe::egui;
use tc_core::agent::AgentKind;
use tc_core::status::Status;
use tc_term::alacritty_terminal::grid::Dimensions;
use tc_term::alacritty_terminal::index::{Column, Line};

use crate::actions::Action;
use crate::app::App;
use crate::devtest;

struct Wait {
    step: String,
    deadline: Instant,
    started: Instant,
}

/// `wait-web`: the front page's last answer (its script, and what it gave), and whether an
/// answer is on its way.
static WEB_ANSWER: parking_lot::Mutex<(Option<(String, String)>, bool)> = parking_lot::Mutex::new((None, false));

thread_local! {
    static WAIT: RefCell<Option<Wait>> = const { RefCell::new(None) };
    static SHOT: RefCell<Option<String>> = const { RefCell::new(None) };
    /// `mark-pane`: a pane remembered, for `expect-marked`.
    static MARKED: std::cell::Cell<Option<tc_core::PaneId>> = const { std::cell::Cell::new(None) };
    /// `frames N label`: how long building the UI takes, over the next N frames.
    static FRAMES: RefCell<Option<(usize, Vec<std::time::Duration>, String)>> = const { RefCell::new(None) };
}

/// Called after each frame's UI is built: collects times for `frames` and keeps frames coming
/// until enough are measured.
pub(crate) fn frame_drawn(ctx: &egui::Context, took: std::time::Duration) {
    FRAMES.with(|f| {
        let mut f = f.borrow_mut();
        let Some((want, times, label)) = f.as_mut() else { return };
        times.push(took);
        if times.len() < *want {
            ctx.request_repaint();
            return;
        }
        let mut ms: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
        ms.sort_by(f64::total_cmp);
        let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
        eprintln!(
            "DEVTEST FRAMES {label}: n={} p50={:.2} ms p95={:.2} ms max={:.2} ms",
            ms.len(),
            at(0.5),
            at(0.95),
            ms[ms.len() - 1]
        );
        *f = None;
    });
}

/// A minimal PNG writer (stored deflate blocks, no compression), enough for test screenshots.
fn write_png(path: &std::path::Path, image: &egui::ColorImage) -> std::io::Result<()> {
    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut body = kind.to_vec();
        body.extend_from_slice(data);
        out.extend_from_slice(&body);
        out.extend_from_slice(&crc32(&body).to_be_bytes());
    }
    let [w, h] = image.size;
    let mut raw = Vec::with_capacity((w * 4 + 1) * h);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            let c = image.pixels[y * w + x];
            raw.extend_from_slice(&[c.r(), c.g(), c.b(), 255]);
        }
    }
    // zlib stream of stored blocks.
    let mut z = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(w as u32).to_be_bytes());
    ihdr.extend_from_slice(&(h as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    std::fs::write(path, out)
}

/// How long a `wait-*` step waits: 8 s, or `TERNARYCODE_DEV_WAIT` seconds (a slow machine: a
/// virtual one running another architecture's build).
fn wait_limit() -> Duration {
    static LIMIT: std::sync::OnceLock<Duration> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| Duration::from_secs(std::env::var("TERNARYCODE_DEV_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(8)))
}

fn status_slug(s: Status) -> &'static str {
    match s {
        Status::Idle => "idle",
        Status::Running => "running",
        Status::NeedsInput => "needs-input",
        Status::Failed(_) => "failed",
        Status::Done => "done",
        Status::CommandDone => "command-done",
        Status::Unknown => "unknown",
        Status::Ended => "ended",
    }
}

fn automation_status_word(status: crate::automations::RunStatus) -> &'static str {
    match status {
        crate::automations::RunStatus::Running => "running",
        crate::automations::RunStatus::NeedsReview => "needs-review",
        crate::automations::RunStatus::Clean => "clean",
        crate::automations::RunStatus::Failed => "failed",
        crate::automations::RunStatus::Cancelled => "cancelled",
    }
}

pub fn screen_text(shared: &tc_term::core::TermShared) -> String {
    let term = shared.term.lock();
    (0..term.screen_lines() as i32)
        .map(|l| {
            let row = &term.grid()[Line(l)];
            (0..term.columns())
                .map(|c| row[Column(c)].c)
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

impl App {
    fn current_screen(&self) -> String {
        self.current_pane()
            .and_then(|id| self.panes.get(&id))
            .map(|p| screen_text(&p.shared))
            .unwrap_or_default()
    }

    fn current_status(&self) -> Option<Status> {
        self.current_pane()
            .and_then(|id| self.panes.get(&id))
            .map(|p| p.tracker.status)
    }

    /// Checks a waiting condition; `Some(ok)` once decided.
    fn wait_check(&self, step: &str) -> Option<bool> {
        let (cmd, arg) = step.split_once(' ').unwrap_or((step, ""));
        match cmd {
            "wait-screen" => Some(self.current_screen().contains(arg)).filter(|ok| *ok),
            // A widget drawn in the last frame, or not drawn any more.
            "wait-shown" => Some(devtest::shown(arg.trim())).filter(|ok| *ok),
            // A project (or worktree) of this name is listed.
            "wait-project" => Some(self.projects.iter().any(|p| p.name == arg.trim())).filter(|ok| *ok),
            "wait-hidden" => Some(!devtest::shown(arg.trim())).filter(|ok| *ok),
            "wait-status" | "hook-latency" => {
                let want = if cmd == "hook-latency" {
                    arg.split_whitespace().nth(2).unwrap_or("")
                } else {
                    arg.trim()
                };
                let now = self.current_status().map(status_slug).unwrap_or("");
                Some(want.split('|').any(|w| w == now)).filter(|ok| *ok)
            }
            // `wait-agent SLUG`: the program running in the current pane is that agent (it
            // started, and has not ended).
            "wait-agent" => {
                let now = self.current_pane().and_then(|id| self.panes.get(&id)).and_then(|p| match &p.tracker.fg {
                    tc_core::status::Foreground::Program { agent: Some(a), .. } => Some(a.slug()),
                    _ => None,
                });
                Some(now == Some(arg.trim())).filter(|ok| *ok)
            }
            "wait-queue" => {
                Some(self.attention_queue().len().to_string() == arg.trim()).filter(|ok| *ok)
            }
            "wait-agy-synced" => {
                let want_active = arg.trim();
                let active_ok = if want_active.is_empty() {
                    true
                } else {
                    self.active_agy_profile_id().as_deref() == Some(want_active)
                };
                let ok = active_ok
                    && !self.agy_vault_busy
                    && !self.agy_quota_refreshing
                    && self.agy_login_pending.is_none();
                Some(ok).filter(|ok| *ok)
            }
            // `wait-automation <name>|<status>`: wait until automation <name> has latest run in <status>
            // (`running`, `needs-review`, `clean`, `failed`, `stopped`).
            "wait-automation" => {
                let (name, want) = arg.split_once('|').unwrap_or((arg.trim(), ""));
                let got = self
                    .automations
                    .iter()
                    .find(|a| a.name == name.trim())
                    .and_then(|a| a.latest_run())
                    .map(|r| match r.status {
                        crate::automations::RunStatus::Running => "running",
                        crate::automations::RunStatus::NeedsReview => "needs-review",
                        crate::automations::RunStatus::Clean => "clean",
                        crate::automations::RunStatus::Failed => "failed",
                        crate::automations::RunStatus::Cancelled => "cancelled",
                    });
                Some(got == Some(want.trim())).filter(|ok| *ok)
            }
            // `wait-file <path>`: waits until a file exists (a helper script's result).
            "wait-file" => Some(std::path::Path::new(arg.trim()).exists()).filter(|ok| *ok),
            // `wait-automation-run <name>|<index>|<status>`: like `wait-automation`, for the run at
            // <index> in the history (0 = latest).
            "wait-automation-run" => {
                let mut it = arg.split('|');
                let (name, ix, want) = (it.next().unwrap_or("").trim(), it.next().unwrap_or("0").trim(), it.next().unwrap_or("").trim());
                let ix: usize = ix.parse().unwrap_or(0);
                let got = self
                    .automations
                    .iter()
                    .find(|a| a.name == name)
                    .and_then(|a| a.runs.get(ix))
                    .map(|r| automation_status_word(r.status));
                Some(got == Some(want)).filter(|ok| *ok)
            }
            // `wait-run-tab-shell <name>|<ix>`: the agent of run <ix>'s tab quit there (its shell is
            // back at its prompt).
            "wait-run-tab-shell" => {
                let (name, ix) = arg.split_once('|').unwrap_or((arg.trim(), "0"));
                let ix: usize = ix.trim().parse().unwrap_or(0);
                let pane = self.automations.iter().find(|a| a.name == name.trim()).and_then(|a| a.runs.get(ix)).and_then(|r| r.live_pane);
                let shell = pane.and_then(|id| self.panes.get(&id)).is_some_and(|p| {
                    p.alive() && p.tracker.agent.is_none() && matches!(p.tracker.fg, tc_core::status::Foreground::Shell)
                });
                Some(shell).filter(|ok| *ok)
            }
            // `wait-session-title`: the focused pane has its agent's name for its conversation.
            "wait-session-title" => {
                let named = self.current_pane().and_then(|id| self.panes.get(&id)).is_some_and(|p| p.session_title.is_some());
                Some(named).filter(|ok| *ok)
            }
            // `wait-automation-live-pane <name>`: waits until the latest run of <name> has spawned
            // its real interactive terminal tab and made its project Active in the sidebar.
            "wait-automation-live-pane" => {
                let name = arg.trim();
                let pane_id = self
                    .automations
                    .iter()
                    .find(|a| a.name == name)
                    .and_then(|a| a.latest_run())
                    .and_then(|r| r.live_pane);
                let live_proj = pane_id.and_then(|id| self.panes.get(&id)).map(|p| p.project);
                let now = Instant::now();
                let active = live_proj.is_some_and(|pid| {
                    let top = self.project(pid).and_then(|p| p.parent).unwrap_or(pid);
                    self.project_activity(pid, now) == crate::ui::grid::Activity::Active
                        || self.project_activity(top, now) == crate::ui::grid::Activity::Active
                });
                Some(pane_id.is_some() && active).filter(|ok| *ok)
            }
            "wait-relay" => {
                let status = self
                    .companion
                    .as_ref()
                    .map(crate::companion::CompanionHandle::relay_status)
                    .unwrap_or_default();
                let ok = match arg.trim() {
                    "connected" => matches!(status, crate::companion::RelayStatus::Connected),
                    "connecting" => matches!(status, crate::companion::RelayStatus::Connecting),
                    "off" => matches!(status, crate::companion::RelayStatus::Off),
                    _ => false,
                };
                Some(ok).filter(|ok| *ok)
            }
            "wait-toast" => {
                Some(self.toasts.iter().any(|t| arg.trim().split('|').any(|w| t.text.contains(w) || t.body.as_deref().is_some_and(|b| b.contains(w))))).filter(|ok| *ok)
            }
            "wait-editor" => {
                let text = self.active.and_then(|id| self.editors.get(&id)).and_then(|e| e.file()).map(|f| f.text.clone()).unwrap_or_default();
                Some(text.contains(&devtest::unescape(arg))).filter(|ok| *ok)
            }
            // `wait-browser TEXT`: the page in front of the open project's Browser panel is at an
            // address, or shows a title, holding TEXT.
            "wait-browser" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let at = |b: &crate::browser::Browser| b.url.contains(arg.trim()) || b.title.contains(arg.trim());
                Some(front.and_then(|id| self.browsers.get(&id)).is_some_and(at)).filter(|ok| *ok)
            }
            // `wait-popups N`: N pop-up windows of pages are open.
            #[cfg(target_os = "macos")]
            "wait-popups" => Some(crate::browser_popup::count().to_string() == arg.trim()).filter(|ok| *ok),
            // `wait-popup TEXT`: the first pop-up's page is at an address, or shows a title,
            // holding TEXT.
            #[cfg(target_os = "macos")]
            "wait-popup" => Some(crate::browser_popup::first_page().is_some_and(|(u, t)| u.contains(arg.trim()) || t.contains(arg.trim()))).filter(|ok| *ok),
            // `wait-popup-title TEXT`: the first pop-up's window title holds TEXT.
            #[cfg(target_os = "macos")]
            "wait-popup-title" => Some(crate::browser_popup::first_title().is_some_and(|t| t.contains(arg.trim()))).filter(|ok| *ok),
            // `wait-dialog TEXT`: the open project's front page shows a dialog saying TEXT.
            "wait-dialog" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let d = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.dialog.as_ref());
                Some(d.is_some_and(|d| d.message.contains(arg.trim()))).filter(|ok| *ok)
            }
            // `wait-download NAME`: the open project's front page downloaded a file of this name.
            "wait-download" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let ok = front.and_then(|id| self.browsers.get(&id)).is_some_and(|b| {
                    b.downloads.iter().any(|d| d.done == Some(true) && d.path.file_name().is_some_and(|n| n.to_string_lossy() == arg.trim()))
                });
                Some(ok).filter(|ok| *ok)
            }
            // `wait-page-find 2/3`: the front page's find bar is at match 2 of 3 ("0/0": none).
            "wait-page-find" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let f = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.find.as_ref());
                Some(f.is_some_and(|f| format!("{}/{}", f.index, f.count.unwrap_or(usize::MAX)) == arg.trim())).filter(|ok| *ok)
            }
            // The front page's Web Inspector is open.
            "wait-inspector" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                Some(front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()).is_some_and(|v| v.is_devtools_open())).filter(|ok| *ok)
            }
            // A page has the keyboard (clicked).
            "wait-page-focus" => Some(self.browser_focus.is_some()).filter(|ok| *ok),
            // `wait-web EXPR => WANT`: a script in the open project's front page gives WANT (as
            // JSON: `"text"`, `true`).
            // `wait-doomed N`: N deleted browser profiles still have data on disk.
            "wait-doomed" => Some(self.settings.web_profiles_doomed.len().to_string() == arg.trim()).filter(|ok| *ok),
            // `wait-store NAME`: the open project's front page is up in browser profile NAME
            // ("default": Default).
            "wait-store" => {
                let want = self.web_store_named(arg.trim())?;
                let front = self.active_project().and_then(|p| p.panel.front);
                Some(front.and_then(|id| self.browsers.get(&id)).is_some_and(|b| b.view.is_some() && b.store == want)).filter(|ok| *ok)
            }
            "wait-web" => {
                let (expr, want) = arg.split_once(" => ")?;
                let (expr, want) = (expr.trim().to_string(), want.trim());
                let front = self.active_project().and_then(|p| p.panel.front);
                let v = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref())?;
                let mut a = WEB_ANSWER.lock();
                if a.0.as_ref().is_some_and(|(e, got)| *e == expr && got == want) {
                    *a = (None, false);
                    return Some(true);
                }
                if !a.1 {
                    a.1 = true;
                    drop(a);
                    let body = format!("try {{ return JSON.stringify(await ({expr})); }} catch (e) {{ return JSON.stringify('error: ' + e); }}");
                    crate::browser::run_js(v, &body, move |out| {
                        let got = out.unwrap_or_else(|e| format!("error: {e}"));
                        let mut a = WEB_ANSWER.lock();
                        if a.0.as_ref().is_none_or(|(_, before)| *before != got) {
                            eprintln!("DEVTEST LOG: wait-web {expr} gives {got}");
                        }
                        *a = (Some((expr, got)), false);
                    });
                }
                None
            }
            // `wait-pages 3,4*`: the open project's panel holds these pages, in this order, the one
            // marked * in front ("-": none).
            "wait-pages" => {
                let now = self.active_project().map(|p| {
                    let v: Vec<String> = p.panel.pages.iter().map(|id| format!("{id}{}", if p.panel.front == Some(*id) { "*" } else { "" })).collect();
                    if v.is_empty() { "-".to_string() } else { v.join(",") }
                });
                Some(now.as_deref() == Some(arg.trim())).filter(|ok| *ok)
            }
            // `wait-page-count N`: the open project's panel holds N pages.
            "wait-page-count" => Some(self.active_project().map(|p| p.panel.pages.len().to_string()).as_deref() == Some(arg.trim())).filter(|ok| *ok),
            // `wait-page ID STATE`: page ID (`front`: the open project's page in front) is
            // asleep, awake, audible, silent, muted, unmuted, editing, the user's (`user`), an agent's
            // (`agent`), or `gone`.
            "wait-page" => {
                let (id, state) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let id = if id == "front" { self.active_project().and_then(|p| p.panel.front) } else { id.parse::<tc_core::PaneId>().ok() };
                let b = id.and_then(|id| self.browsers.get(&id));
                let ok = match (state.trim(), b) {
                    ("gone", b) => b.is_none(),
                    (_, None) => false,
                    ("asleep", Some(b)) => b.view.is_none(),
                    ("awake", Some(b)) => b.view.is_some(),
                    ("audible", Some(b)) => b.state.audible,
                    ("silent", Some(b)) => !b.state.audible,
                    ("muted", Some(b)) => b.muted && b.state.muted,
                    ("unmuted", Some(b)) => !b.muted && !b.state.muted,
                    ("editing", Some(b)) => b.state.editing,
                    ("user", Some(b)) => b.owner.is_none(),
                    ("agent", Some(b)) => b.owner.is_some(),
                    _ => false,
                };
                Some(ok).filter(|ok| *ok)
            }
            // `wait-panel shown|hidden|stacked|float|max`: how the open project's panel shows in
            // Focus ("stacked": shown, the terminals stacked beside it).
            "wait-panel" => {
                let id = self.active?;
                let p = self.panel_of(id)?;
                let shown = self.panel_page(id).is_some();
                let ok = match arg.trim() {
                    "hidden" => !shown,
                    "shown" => shown && !p.floating && !p.max,
                    "stacked" => shown && p.stacked,
                    "float" => shown && p.floating,
                    "max" => shown && p.max,
                    _ => false,
                };
                Some(ok).filter(|ok| *ok)
            }
            "wait-review" => {
                let r = self.review.as_ref();
                let kinds: String = r
                    .map(|r| {
                        let mut v: Vec<String> = r.files.iter().map(|f| format!("{:?}:{}", f.kind, f.path)).collect();
                        v.sort();
                        v.join(",")
                    })
                    .unwrap_or_default();
                Some(r.is_some_and(|r| !r.loading) && kinds == arg.trim()).filter(|ok| *ok)
            }
            "wait-snapshot" => {
                let done = self.current_pane().and_then(|id| self.panes.get(&id)).is_some_and(|p| p.run_snapshot.is_some());
                Some(done).filter(|ok| *ok)
            }
            // `wait-doc kind=pdf pages=4 rendered=1`: the editor's document, as `DocView::facts`
            // tells it (every word given must be among them).
            "wait-doc" => {
                let f = self.editors.get(&self.active?)?.file()?;
                let facts = f.doc.as_ref()?.facts();
                // `rendered>0`: a number above; else the fact as written.
                let holds = |w: &str| match w.split_once('>') {
                    Some((k, v)) => facts.split(' ').filter_map(|x| x.split_once('=')).any(|(fk, fv)| {
                        fk == k && fv.parse::<i64>().ok().zip(v.parse::<i64>().ok()).is_some_and(|(a, b)| a > b)
                    }),
                    None => facts.split(' ').any(|x| x == w),
                };
                Some(arg.split_whitespace().all(holds)).filter(|ok| *ok)
            }
            "wait-conflict" => {
                let c = self.active.and_then(|id| self.editors.get(&id)).and_then(|e| e.file()).is_some_and(|f| f.conflict);
                Some(c).filter(|ok| *ok)
            }
            // `wait-active main.rs`: the name of the active editor file.
            "wait-active" => {
                let f = self.editors.get(&self.active?)?.file()?;
                Some(f.name() == arg.trim()).filter(|ok| *ok)
            }
            // `wait-diag 1 0`: errors and warnings in the active file.
            "wait-diag" => {
                let f = self.editors.get(&self.active?)?.file()?;
                let got = self.lsp.counts(&f.path);
                let want: Vec<usize> = arg.split_whitespace().filter_map(|n| n.parse().ok()).collect();
                Some(want == [got.0, got.1]).filter(|ok| *ok)
            }
            "wait-completion" => Some(self.lsp.ide.completion.as_ref().is_some_and(|c| !c.shown.is_empty())).filter(|ok| *ok),
            "wait-hover" => Some(self.lsp.ide.hover.is_some()).filter(|ok| *ok),
            "wait-signature" => Some(self.lsp.ide.signature.is_some()).filter(|ok| *ok),
            "wait-rename" => Some(self.lsp.ide.rename.is_some()).filter(|ok| *ok),
            // `wait-locations 2`: places listed in the palette (references, symbols…).
            "wait-locations" => {
                let n: usize = arg.trim().parse().ok()?;
                Some(self.palette.as_ref().is_some_and(|p| p.locations.len() == n)
                    || self.lsp.navigation.count(self.active?) == Some(n)).filter(|ok| *ok)
            }
            // `wait-lsp ready|starting|missing|failed`: the active file's language server.
            "wait-lsp" => {
                let f = self.editors.get(&self.active?)?.file()?;
                let state = match &self.lsp.server_for(&f.path)?.state {
                    crate::lsp::ServerState::Ready => "ready",
                    crate::lsp::ServerState::Starting => "starting",
                    crate::lsp::ServerState::Missing => "missing",
                    crate::lsp::ServerState::Failed(_) => "failed",
                };
                Some(state == arg.trim()).filter(|ok| *ok)
            }
            // `wait-find 3`: matches of the editor's find bar; `wait-caret 2`: the caret's line.
            "wait-find" | "wait-caret" | "wait-column" => {
                let e = self.editors.get(&self.active?)?;
                let n: usize = arg.trim().parse().ok()?;
                let ok = if cmd == "wait-find" {
                    e.find.as_ref().is_some_and(|f| f.matches.len() == n)
                } else if cmd == "wait-column" {
                    e.file().is_some_and(|f| f.caret.1 == n)
                } else {
                    e.file().is_some_and(|f| f.caret.0 == n)
                };
                Some(ok).filter(|ok| *ok)
            }
            // `wait-tabs 0:2,4 1:3`: the active project's tabs and the panes in each.
            "wait-tabs" => {
                let p = self.active_project()?;
                let now: Vec<String> = p
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let ids: Vec<String> = t.layout.panes().iter().map(|x| x.to_string()).collect();
                        format!("{i}:{}", ids.join(","))
                    })
                    .collect();
                Some(now.join(" ") == arg.trim()).filter(|ok| *ok)
            }
            // File tree, git and editor of the active project, by path relative to it.
            "wait-tree" | "wait-git" | "wait-open" => {
                let id = self.active?;
                let root = self.project(id)?.path.clone();
                let (rel, extra) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let path = root.join(rel);
                let ok = match cmd {
                    "wait-tree" => self.explorers.get(&id).is_some_and(|e| e.shows(&path)),
                    "wait-git" => self
                        .project(id)
                        .and_then(|p| p.git.as_ref())
                        .and_then(|g| g.changes.get(&path))
                        .is_some_and(|c| c.letter() == extra),
                    _ => self
                        .editors
                        .get(&id)
                        .is_some_and(|e| e.file().is_some_and(|f| f.path == path && match extra {
                            "preview" => f.preview,
                            "pinned" => !f.preview,
                            _ => true,
                        }))
                        && self.project(id).is_some_and(|p| {
                            p.stage_view == crate::project::StageView::File(path.clone())
                                || (self.panel_expanded(id)
                                    && self.panel_tab(id) == Some(crate::ui::panel::PanelTab::Files))
                        }),
                };
                Some(ok).filter(|ok| *ok)
            }
            _ => Some(true),
        }
    }

    /// Saves a screenshot asked for by `shot` (it arrives as an input event of a drawn frame).
    pub(crate) fn devtest_screenshot(&mut self, ctx: &egui::Context) {
        if let Some(name) = SHOT.with(|s| s.borrow().clone()) {
            let image = ctx.input(|i| {
                i.raw.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            match image {
                Some(image) => {
                    let dir = std::env::var_os("TERNARYCODE_SHOT_DIR")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(std::env::temp_dir);
                    let path = dir.join(format!("{name}.png"));
                    let ok = write_png(&path, &image).is_ok();
                    self.devtest.check(ok, &format!("shot {}", path.display()));
                    SHOT.with(|s| *s.borrow_mut() = None);
                }
                None => ctx.request_repaint_after(Duration::from_millis(20)),
            }
        }
    }

    pub(crate) fn run_devtest(&mut self, ctx: &egui::Context) {
        if SHOT.with(|s| s.borrow().is_some()) {
            return;
        }
        // A condition being waited for.
        let waiting = WAIT.with(|w| w.borrow().as_ref().map(|w| (w.step.clone(), w.deadline, w.started)));
        if let Some((step, deadline, started)) = waiting {
            ctx.request_repaint_after(Duration::from_millis(20));
            match self.wait_check(&step) {
                Some(true) => {
                    let ms = started.elapsed().as_secs_f64() * 1000.0;
                    self.devtest.check(true, &format!("{step} ({ms:.0} ms)"));
                    WAIT.with(|w| *w.borrow_mut() = None);
                }
                _ if Instant::now() > deadline => {
                    let detail = format!(
                        "{step} (status {:?}, screen tail: {:?})",
                        self.current_status(),
                        self.current_screen().lines().rfind(|l| !l.trim().is_empty()).unwrap_or("")
                    );
                    self.devtest.check(false, &detail);
                    WAIT.with(|w| *w.borrow_mut() = None);
                }
                _ => return,
            }
        }
        let Some(step) = self.devtest.next(ctx) else {
            return;
        };
        let (cmd, arg) = step.split_once(' ').unwrap_or((step.as_str(), ""));
        match cmd {
            "key" => devtest::key(arg),
            "keys" => devtest::type_text(&devtest::unescape(arg)),
            // `dump-screen <path>`: writes the current pane's screen text (as the companion sends it).
            "dump-screen" => {
                let text = self.current_screen();
                if let Err(e) = std::fs::write(crate::app::absolute(arg.trim()), text) {
                    self.devtest.check(false, &format!("dump-screen {arg}: {e}"));
                }
            }
            // `pane-input <text>`: writes bytes straight to the current pane's program (`\e`,
            // `\r`, `\n`, `\t`), as the companion's raw input does.
            "pane-input" => {
                let bytes = devtest::unescape(arg).into_bytes();
                if let Some(p) = self.current_pane().and_then(|id| self.panes.get_mut(&id)) {
                    p.input(bytes);
                }
            }
            // `mouse down|drag|up <widget>[@fx,fy]`: one event at a point of a widget (fractions
            // of its size; the centre by default). A drag is several steps a frame apart.
            "mouse" => {
                let (kind, target) = arg.trim().split_once(' ').unwrap_or(("up", arg.trim()));
                let (name, at) = target.split_once('@').unwrap_or((target, "0.5,0.5"));
                let (fx, fy) = at
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)))
                    .unwrap_or((0.5, 0.5));
                match devtest::rect_of(name) {
                    Some(r) => devtest::mouse(kind, r.lerp_inside(egui::vec2(fx, fy))),
                    None => self.devtest.check(false, &format!("mouse: no widget named {name}")),
                }
            }
            // `set-clipboard-files <path1>|<path2>...`: overrides the OS file clipboard for E2E
            // paste checks without clobbering the host machine's clipboard.
            "set-clipboard-files" => {
                let raw = arg.trim();
                if raw.is_empty() {
                    crate::platform::set_e2e_clipboard_files(None);
                } else {
                    let paths = raw
                        .split('|')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| std::path::PathBuf::from(devtest::unescape(s)))
                        .collect();
                    crate::platform::set_e2e_clipboard_files(Some(paths));
                }
            }
            // `drop <widget>[@fx,fy] <path>`: files dropped at a point of a widget (an OS drag
            // can't be injected): typed into the terminal there, copied into a Files tree folder,
            // or added as a project.
            "drop" => {
                let (target, path) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let (name, at) = target.split_once('@').unwrap_or((target, "0.5,0.5"));
                let (fx, fy) = at
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)))
                    .unwrap_or((0.5, 0.5));
                match devtest::rect_of(name) {
                    Some(r) => {
                        let pos = r.lerp_inside(egui::vec2(fx, fy));
                        let drop_target = self.drop_target_at(pos);
                        self.route_drop(drop_target, vec![std::path::PathBuf::from(devtest::unescape(path))]);
                        ctx.request_repaint();
                    }
                    None => self.devtest.check(false, &format!("drop: no widget named {name}")),
                }
            }
            // `scroll <widget>[@fx,fy] <dy>`: the mouse wheel over a widget (negative: down).
            "scroll" => {
                let (target, dy) = arg.trim().rsplit_once(' ').unwrap_or((arg.trim(), "0"));
                let (name, at) = target.split_once('@').unwrap_or((target, "0.5,0.5"));
                let (fx, fy) = at
                    .split_once(',')
                    .and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?)))
                    .unwrap_or((0.5, 0.5));
                match devtest::rect_of(name) {
                    Some(r) => {
                        devtest::wheel(r.lerp_inside(egui::vec2(fx, fy)), dy.parse().unwrap_or(0.0));
                        ctx.request_repaint();
                    }
                    None => self.devtest.check(false, &format!("scroll: no widget named {name}")),
                }
            }
            "click" | "double-click" => match devtest::rect_of(arg) {
                Some(r) => devtest::click(r.center(), if cmd == "double-click" { 2 } else { 1 }, false),
                None => self.devtest.check(false, &format!("click: no widget named {arg}")),
            },
            // `click-web-profile NAME`: the profile's row in an open profiles list ("global",
            // "default", or a profile's name); `click-web-profile-more NAME`: its ⋯ in Settings.
            "click-web-profile" | "click-web-profile-more" => {
                let key = match arg.trim() {
                    "global" => Some("global".to_string()),
                    name => self.web_store_named(name).map(|s| s.unwrap_or_else(|| tc_core::model::WEB_DEFAULT.to_string())),
                };
                let prefix = if cmd == "click-web-profile" { "web-profile-item" } else { "web-profile-more" };
                match key.and_then(|k| devtest::rect_of(&format!("{prefix}:{k}"))) {
                    Some(r) => devtest::click(r.center(), 1, false),
                    None => self.devtest.check(false, &format!("{cmd}: no row for {arg}")),
                }
            }
            // `expect-web-profiles N D`: N profiles besides Default, D deleted ones whose data is
            // not gone yet.
            "expect-web-profiles" => {
                let got = format!("{} {}", self.settings.web_profiles.len(), self.settings.web_profiles_doomed.len());
                self.devtest.check(got == arg.trim(), &format!("expect-web-profiles {arg} (got {got})"));
            }
            // `expect-store-gone NAME_ID_FILE`: the data of the profile whose id the file holds is
            // gone from this system's disk where the app keeps it (Linux, Windows: its folder).
            "expect-web-store-dir" => {
                let (id, want) = arg.trim().split_once(' ').unwrap_or((arg.trim(), "yes"));
                let id = std::fs::read_to_string(crate::app::absolute(id)).map(|s| s.trim().to_string()).unwrap_or_else(|_| id.to_string());
                #[cfg(windows)]
                let dir = crate::browser_win::profile_dir(&id).unwrap_or_default();
                #[cfg(not(windows))]
                let dir = crate::paths::data_dir().join("WebKitGTK-profiles").join(&id);
                let there = dir.exists();
                self.devtest.check(there == (want == "yes"), &format!("expect-web-store-dir {} exists: {there}, want {want}", dir.display()));
            }
            // `save-web-profile-id NAME FILE`: writes the profile's id to FILE (to check its data
            // on disk later).
            "save-web-profile-id" => {
                let (pname, file) = arg.trim().rsplit_once(' ').unwrap_or((arg.trim(), ""));
                let id = self.web_store_named(pname).flatten().unwrap_or_default();
                let ok = !id.is_empty() && std::fs::write(crate::app::absolute(file), &id).is_ok();
                self.devtest.check(ok, &format!("save-web-profile-id {pname} -> {file}"));
            }
            "focus-pane" => {
                let n: usize = arg.trim().parse().unwrap_or(0);
                let pane = self
                    .active_project()
                    .and_then(|p| p.tab())
                    .and_then(|t| t.layout.panes().get(n).copied());
                match pane {
                    Some(p) => self.actions.push(Action::FocusPane(p)),
                    None => self.devtest.check(false, &format!("focus-pane {n}: no such pane")),
                }
            }
            "action" => {
                let (name, rest) = arg.split_once(' ').unwrap_or((arg, ""));
                let action = match name {
                    "add-project" => Some(Action::AddProjectPath(crate::app::absolute(rest.trim()))),
                    "split-right" => Some(Action::SplitRight),
                    "split-down" => Some(Action::SplitDown),
                    "new-tab" => Some(Action::NewTab),
                    "select-tab" => rest.trim().parse().ok().map(Action::SelectTab),
                    "close-pane" => Some(Action::ClosePane),
                    "next-attention" => Some(Action::NextAttention),
                    "back-attention" => Some(Action::BackAttention),
                    "run" => Some(Action::RunPreset(rest.trim().to_string())),
                    // As Run Agent's "This Tab" / "New Tab" (its first choice).
                    "run-agent" => Some(Action::RunAgent(rest.trim().to_string(), crate::actions::Launch::New, 0, None)),
                    "select" => rest.trim().parse().ok().map(Action::SelectProjectIndex),
                    "palette" => Some(Action::Palette),
                    "prompts" => Some(Action::OpenPrompts),
                    "ask-selection" => Some(Action::AskAgentSelection),
                    "pick" => Some(Action::PickPreset),
                    "files-scope" => Some(Action::QuickOpen),
                    "grid" => Some(Action::SetView(tc_core::model::View::Grid)),
                    "history" => Some(Action::History),
                    "services" => Some(Action::ShowServices),
                    "move-up" => Some(Action::MoveActiveProject(true)),
                    "move-down" => Some(Action::MoveActiveProject(false)),
                    "expand-panel" => Some(Action::TogglePanelExpanded),
                    "inbox" => Some(Action::SetView(tc_core::model::View::Inbox)),
                    "automations" => Some(Action::SetView(tc_core::model::View::Automations)),
                    "new-automation" => Some(Action::NewAutomation(None)),
                    "grid-all" => Some(Action::GridFilter(tc_core::model::GridFilter::All)),
                    "grid-waiting" => Some(Action::GridFilter(tc_core::model::GridFilter::Waiting)),
                    "ide" => {
                        use crate::lsp::{Goto, IdeCmd};
                        let cmd = match rest.trim() {
                            "def" => Some(IdeCmd::Goto(Goto::Definition)),
                            "typedef" => Some(IdeCmd::Goto(Goto::TypeDefinition)),
                            "impl" => Some(IdeCmd::Goto(Goto::Implementation)),
                            "refs" => Some(IdeCmd::References),
                            "peek" => Some(IdeCmd::Peek),
                            "incoming" => Some(IdeCmd::Calls(true)),
                            "outgoing" => Some(IdeCmd::Calls(false)),
                            "split" => Some(IdeCmd::SplitEditor),
                            "impact" => Some(IdeCmd::Delegate(true)),
                            "delegate" => Some(IdeCmd::Delegate(false)),
                            "occurrences" => Some(IdeCmd::EditOccurrences),
                            "rename" => Some(IdeCmd::Rename),
                            "actions" => Some(IdeCmd::CodeActions),
                            "run-action" => Some(IdeCmd::RunAction(0)),
                            "format" => Some(IdeCmd::Format),
                            "symbols" => Some(IdeCmd::Symbols),
                            "problems" => Some(IdeCmd::Problems),
                            "back" => Some(IdeCmd::Back),
                            "forward" => Some(IdeCmd::Forward),
                            "complete" => Some(IdeCmd::Complete(true)),
                            "signature" => Some(IdeCmd::Signature),
                            "undo" => Some(IdeCmd::UndoRefactor),
                            _ => None,
                        };
                        cmd.map(Action::Ide)
                    }
                    "grid-active" => Some(Action::GridFilter(tc_core::model::GridFilter::Active)),
                    "grid-columns" => rest.trim().parse().ok().map(Action::GridColumns),
                    "focus" => Some(Action::SetView(tc_core::model::View::Focus)),
                    "save" => Some(Action::SaveFile),
                    "find" => Some(Action::Find),
                    "find-all" => Some(Action::FindAll),
                    "review" => Some(Action::Review),
                    "review-agent" => Some(Action::ReviewAgent),
                    "new-browser-tab" => Some(Action::NewBrowserTab),
                    "reopen-page" => Some(Action::ReopenClosedPage),
                    "show-browser" => Some(Action::ShowBrowser),
                    "browser-address" => Some(Action::BrowserAddress),
                    "browser-reload" => Some(Action::BrowserReload),
                    "browser-pick" => Some(Action::BrowserPickElement),
                    "open-web" => Some(Action::OpenWeb(rest.trim().to_string())),
                    // Browser profiles, by name ("default": Default; "global": the Global
                    // choice), for the project in view.
                    "web-profile-new" => Some(Action::CreateWebProfile { name: rest.trim().to_string(), color: 3, project: self.active }),
                    "web-profile-use" => self.active.map(|pid| {
                        let key = match rest.trim() {
                            "global" => None,
                            "default" => Some(tc_core::model::WEB_DEFAULT.to_string()),
                            name => Some(self.web_store_named(name).flatten().unwrap_or_else(|| "missing".into())),
                        };
                        Action::SetWebProfile(pid, key)
                    }),
                    "web-profile-global" => Some(Action::SetGlobalWebProfile(self.web_store_named(rest.trim()).flatten())),
                    "web-profile-clear" => self.web_store_named(rest.trim()).map(Action::ClearWebProfileNow),
                    "web-profile-ask-clear" => self.web_store_named(rest.trim()).map(Action::ClearWebProfile),
                    "web-profile-delete" => self.web_store_named(rest.trim()).flatten().map(Action::DeleteWebProfileNow),
                    "web-profile-ask-delete" => self.web_store_named(rest.trim()).flatten().map(Action::DeleteWebProfile),
                    "web-profile-dialog" => Some(Action::NewWebProfile(self.active)),
                    "web-profiles" => Some(Action::ManageWebProfiles),
                    "force-save" => Some(Action::ForceSave),
                    "reload" => Some(Action::ReloadFile),
                    "editor" => Some(Action::ToggleEditor),
                    "files" => Some(Action::ToggleFiles),
                    "zen" => Some(Action::ToggleZenMode),
                    "drawer" => Some(Action::ToggleDrawer),
                    "dock-right" => Some(Action::SetDrawerDock(tc_core::model::DrawerDock::Right)),
                    "dock-bottom" => Some(Action::SetDrawerDock(tc_core::model::DrawerDock::Bottom)),
                    "drawer-terminals" => Some(Action::SetDrawerTab(tc_core::model::DrawerTab::Terminals)),
                    "drawer-logs" => Some(Action::SetDrawerTab(tc_core::model::DrawerTab::Logs)),
                    "drawer-problems" => Some(Action::SetDrawerTab(tc_core::model::DrawerTab::Problems)),
                    "profiles" => Some(Action::OpenProfiles),
                    "agy-switch" => Some(Action::AgySwitchAccount(rest.trim().to_string())),
                    "agy-login" => Some(Action::LoginProfile(rest.trim().to_string())),
                    "test-profile" => Some(Action::TestProfile(rest.trim().to_string())),
                    "monitor" => Some(Action::OpenMonitor),
                    "pairing" => Some(Action::OpenPhonePairing),
                    "toggle-companion" => Some(Action::ToggleCompanionServer),
                    "toggle-relay" => Some(Action::ToggleCompanionRelay),
                    "dismiss-rate-limit" => self.current_pane().map(Action::DismissRateLimit),
                    "open-companion-web" => self.companion.as_ref().map(|srv| {
                        Action::OpenWeb(format!("http://127.0.0.1:{}/?pair={}", srv.port, srv.pair_token()))
                    }),
                    "sidebar" => Some(Action::ToggleSidebar),
                    "attention" => Some(Action::ToggleAttention),
                    "rename" => self.project(self.active.unwrap_or_default()).map(|p| Action::RenamePath(p.path.join(rest.trim()))),
                    "settings" => Some(Action::Settings),
                    "add-dialog" => Some(Action::AddProject),
                    "integrations" => Some(Action::Integrations),
                    "install" => AgentKind::from_slug(rest.trim()).map(Action::PlanInstall),
                    "confirm-install" => Some(Action::ConfirmInstall),
                    "uninstall" => AgentKind::from_slug(rest.trim()).map(Action::UninstallNow),
                    "quit" => Some(Action::Quit),
                    // Worktrees: `worktree <preset> <name> <base>` makes one of the project in
                    // view; the others act on the worktree in view (or its project).
                    "worktree" => {
                        let mut words = rest.split_whitespace();
                        match (words.next(), words.next(), words.next()) {
                            (Some(preset), Some(name), Some(base)) => {
                                Some(Action::NewWorktree { preset: preset.into(), name: name.into(), base: base.into(), model: None, profile: None })
                            }
                            _ => None,
                        }
                    }
                    "merge-worktree" => self.active.map(Action::MergeWorktree),
                    "remove-worktree" => self.active.map(Action::RemoveWorktree),
                    "worktree-setup" => self.active.and_then(|id| self.root_project(id)).map(|p| Action::WorktreeSetup(p.id)),
                    "fold" => self.active.and_then(|id| self.root_project(id)).map(|p| Action::ToggleWorktrees(p.id)),
                    "select-name" => self.projects.iter().find(|p| p.name == rest.trim()).map(|p| Action::SelectProject(p.id)),
                    // Run Agent opens on "New worktree" in the project in view.
                    "prefer-worktree" => {
                        if let Some(id) = self.active.and_then(|id| self.root_project(id)).map(|p| p.id)
                            && let Some(p) = self.project_mut(id)
                        {
                            p.new_worktree = true;
                        }
                        Some(Action::PickPreset)
                    }
                    _ => None,
                };
                match action {
                    Some(a) => self.actions.push(a),
                    // Settings, at its Browser page.
                    None if name == "settings-browser" => {
                        self.dialog = Some(crate::app::Dialog::Settings(crate::ui::settings::SettingsPage::Browser));
                    }
                    None => self.devtest.check(false, &format!("unknown action {arg}")),
                }
            }
            // `goto path line col` (0-based): the caret to a place, as a jump would put it.
            "goto" => {
                let mut parts = arg.split_whitespace();
                let path = crate::app::absolute(parts.next().unwrap_or(""));
                let line = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                let col = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                self.actions.push(Action::GotoLocation(path, line, col));
            }
            "open-file" => {
                let (path, line) = arg.trim().rsplit_once(':').and_then(|(p, l)| l.parse().ok().map(|l| (p, Some(l)))).unwrap_or((arg.trim(), None));
                self.actions.push(Action::OpenFile(crate::app::absolute(path), line));
            }
            "write-file" => {
                let (path, content) = arg.split_once(' ').unwrap_or((arg, ""));
                let ok = std::fs::write(crate::app::absolute(path), devtest::unescape(content)).is_ok();
                self.devtest.check(ok, &format!("write-file {path}"));
            }
            "rm-file" => {
                let ok = std::fs::remove_file(crate::app::absolute(arg.trim())).is_ok();
                self.devtest.check(ok, &format!("rm-file {arg}"));
            }
            "expect-file" => {
                let (path, content) = arg.split_once(' ').unwrap_or((arg, ""));
                let disk = std::fs::read_to_string(crate::app::absolute(path)).unwrap_or_default();
                let want = devtest::unescape(content);
                self.devtest.check(disk.contains(&want), &format!("expect-file {path} contains {want:?} (disk: {disk:?})"));
            }
            "expect-not-file" => {
                let (path, content) = arg.split_once(' ').unwrap_or((arg, ""));
                let disk = std::fs::read_to_string(crate::app::absolute(path)).unwrap_or_default();
                let want = devtest::unescape(content);
                self.devtest.check(!disk.contains(&want), &format!("expect-not-file {path} lacks {want:?}"));
            }
            "wait-screen" | "wait-status" | "wait-agent" | "wait-queue" | "wait-automation" | "wait-run-tab-shell" | "wait-session-title" | "wait-automation-run" | "wait-file" | "wait-automation-live-pane" | "wait-relay" | "wait-editor" | "wait-conflict" | "wait-browser" | "wait-column"
            | "wait-review" | "wait-snapshot" | "wait-tree" | "wait-git" | "wait-open" | "wait-tabs" | "wait-pages" | "wait-page" | "wait-page-count" | "wait-panel" | "wait-popups" | "wait-popup" | "wait-popup-title" | "wait-dialog" | "wait-download" | "wait-page-find" | "wait-inspector" | "wait-find" | "wait-caret"
            | "wait-active" | "wait-diag" | "wait-completion" | "wait-hover" | "wait-signature" | "wait-rename" | "wait-locations"
            | "wait-lsp" | "wait-doc" | "wait-toast" | "wait-shown" | "wait-hidden" | "wait-project" | "wait-page-focus" | "wait-web" | "wait-store" | "wait-doomed"
            | "wait-agy-synced" => {
                WAIT.with(|w| {
                    *w.borrow_mut() = Some(Wait {
                        step: step.clone(),
                        deadline: Instant::now() + wait_limit(),
                        started: Instant::now(),
                    })
                });
            }
            "hook-latency" => {
                // Runs the real hook program with the current pane's environment and waits for
                // the pane's status: program start, socket, server, UI frame, tracker.
                let mut parts = arg.split_whitespace();
                let (agent, event, _status, kind) =
                    (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next(), parts.next());
                let env = self
                    .current_pane()
                    .and_then(|id| self.panes.get(&id))
                    .and_then(|p| p.hook_env.clone().map(|(s, t)| (p.id, s, t)));
                match env {
                    Some((pane, sock, token)) => {
                        let payload = match kind {
                            Some(k) => format!(r#"{{"notification_type":"{k}","message":"devtest {event}"}}"#),
                            None => r#"{"message":"devtest"}"#.to_string(),
                        };
                        let started = Instant::now();
                        let result = crate::platform::command(&self.hook_bin.bin)
                            .args([agent, event, &payload])
                            .env(tc_agent::ENV_SOCK, sock)
                            .env(tc_agent::ENV_PANE, pane.to_string())
                            .env(tc_agent::ENV_TOKEN, token)
                            .status();
                        if result.is_err() {
                            self.devtest.check(false, &format!("hook program missing: {}", self.hook_bin.bin.display()));
                        } else {
                            WAIT.with(|w| {
                                *w.borrow_mut() = Some(Wait {
                                    step: step.clone(),
                                    deadline: started + Duration::from_secs(3),
                                    started,
                                })
                            });
                        }
                    }
                    None => self.devtest.check(false, "hook-latency: no pane with a hook environment"),
                }
            }
            // `toast ok|info|warn|err|worktree TITLE[\nBODY][|ACTION]`: a toast, as the app shows
            // them (the action goes to the next waiting agent).
            "toast" => {
                let (kind, rest) = arg.trim().split_once(' ').unwrap_or(("info", arg.trim()));
                let kind = match kind {
                    "ok" => crate::app::ToastKind::Ok,
                    "warn" => crate::app::ToastKind::Warn,
                    "err" => crate::app::ToastKind::Err,
                    "worktree" => crate::app::ToastKind::Worktree,
                    _ => crate::app::ToastKind::Info,
                };
                let text = devtest::unescape(rest);
                let (text, action) = match text.split_once('|') {
                    Some((t, a)) => (t.to_string(), Some((a.to_string(), Action::NextAttention))),
                    None => (text, None),
                };
                self.toast_with(kind, text, action);
            }
            "hook" | "hook-session" => {
                // `hook PANE AGENT EVENT [KIND [MESSAGE…]]`: the real hook program, for any pane
                // (`.`: the one in view).
                let session = cmd == "hook-session";
                let mut parts = arg.split_whitespace();
                // `.` is the pane in view.
                let pane: u64 = match if session { Some(".") } else { parts.next() } {
                    Some(".") => self.current_pane().unwrap_or(0),
                    p => p.and_then(|p| p.parse().ok()).unwrap_or(0),
                };
                let (agent, event, kind) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next());
                let message = parts.collect::<Vec<_>>().join(" ");
                let message = if message.is_empty() { "Allow Bash: cargo test --workspace".to_string() } else { message };
                let Some((sock, token)) = self.panes.get(&pane).and_then(|p| p.hook_env.clone()) else {
                    self.devtest.check(false, &format!("hook: no pane {pane}"));
                    return;
                };
                let (event, payload) = if session {
                    let payload = if agent == "codex" { serde_json::json!({"thread_id": event}) } else { serde_json::json!({"session_id": event}) };
                    ("SessionStart", payload.to_string())
                } else { (event, match kind {
                    // The message also as a prompt (UserPromptSubmit) and as last words (Stop).
                    Some(k) => serde_json::json!({"notification_type": k, "message": message, "prompt": message, "lastUserInput": message, "last_assistant_message": message}).to_string(),
                    None => r#"{"message":"devtest"}"#.to_string(),
                }) };
                let _ = crate::platform::command(&self.hook_bin.bin)
                    .args([agent, event, &payload])
                    .env(tc_agent::ENV_SOCK, sock)
                    .env(tc_agent::ENV_PANE, pane.to_string())
                    .env(tc_agent::ENV_TOKEN, token)
                    .status();
            }
            // `expect-no-lsp`: no language server serves the active file (servers on demand
            // start at an edit or a language feature, not when a file is opened).
            "expect-no-lsp" => {
                let file = self.active.and_then(|id| self.editors.get(&id)).and_then(|e| e.file()).map(|f| f.path.clone());
                let served = file.as_ref().is_some_and(|f| self.lsp.server_for(f).is_some());
                self.devtest.check(file.is_some() && !served, "expect-no-lsp");
            }
            // `expect-tile-tab <project> <i>`: the project's Grid tile shows its tab `i`.
            "expect-tile-tab" => {
                let (name, want) = arg.trim().rsplit_once(' ').unwrap_or((arg.trim(), "0"));
                let shown = self.projects.iter().find(|p| p.name == name).map(|p| {
                    if p.tabs.len() <= 1 {
                        0
                    } else {
                        self.grid_pick.get(&p.id).and_then(|g| p.tab_of(g.pane)).unwrap_or(usize::MAX)
                    }
                });
                let want: usize = want.parse().unwrap_or(0);
                self.devtest.check(shown == Some(want), &format!("expect-tile-tab {name} {want} (shows {shown:?})"));
            }
            // `expect-tab <i>`: the open project shows its tab `i` (in Focus).
            "expect-tab" => {
                let tab = self.active_project().map(|p| p.active_tab);
                let want: usize = arg.trim().parse().unwrap_or(0);
                self.devtest.check(tab == Some(want), &format!("expect-tab {want} (open: {tab:?})"));
            }
            "expect-project" => {
                let name = self.active_project().map(|p| p.name.clone()).unwrap_or_default();
                self.devtest.check(name == arg.trim(), &format!("expect-project {arg} (got {name})"));
            }
            "close-window" => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            "echo-latency" => {
                // Types a marker at the shell prompt and waits until the echo is on screen:
                // PTY write, shell echo, read, parse, wake-up. A new one each time, so one still
                // on screen from an earlier step does not count (digits only: measure-gate-b.sh
                // reads `tc\d+`; the count leads, the time has a fixed width, so none is part of
                // an earlier one).
                static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                let marker = format!("tc{n}{:06}", now.as_millis() % 1_000_000);
                if let Some(p) = self.current_pane().and_then(|id| self.panes.get(&id)) {
                    p.write(marker.clone().into_bytes());
                    WAIT.with(|w| {
                        *w.borrow_mut() = Some(Wait {
                            step: format!("wait-screen {marker}"),
                            deadline: Instant::now() + Duration::from_secs(2),
                            started: Instant::now(),
                        })
                    });
                }
            }
            "clear-line" => {
                if let Some(p) = self.current_pane().and_then(|id| self.panes.get(&id)) {
                    p.write(vec![0x15]);
                }
            }
            "log-mem" => {
                let mb = tc_agent::proc::own_resident_bytes().unwrap_or(0) as f64 / (1024.0 * 1024.0);
                eprintln!("DEVTEST MEM {arg}: {mb:.1} MB, {} panes", self.panes.len());
            }
            "expect-alive" => {
                let alive = self.panes.values().filter(|p| p.alive()).count();
                self.devtest.check(
                    alive.to_string() == arg.trim(),
                    &format!("expect-alive {arg} (got {alive})"),
                );
            }
            "resizes" => {
                let n: u32 = self.panes.values().map(|p| p.resizes).sum();
                eprintln!("DEVTEST RESIZES {arg}: {n}");
            }
            // `expect-fill 3`: pane 3's terminal has the size of where it is drawn (its Grid tile,
            // or its place in the Focus view).
            "expect-fill" => {
                let id: u64 = arg.trim().parse().unwrap_or(0);
                let want = if self.view == tc_core::model::View::Grid {
                    let cell = tc_term::widget::cell_size(&self.ctx, self.settings.font_size * crate::ui::grid::TILE_FONT);
                    devtest::rect_of(&format!("tile-pane:{id}")).map(|r| tc_term::widget::grid_for(r, cell))
                } else {
                    self.panes.get(&id).and_then(|p| p.view.grid)
                };
                let got = self.panes.get(&id).map(|p| {
                    use tc_term::alacritty_terminal::grid::Dimensions;
                    let term = p.shared.term.lock();
                    tc_term::core::GridSize { cols: term.columns(), rows: term.screen_lines() }
                });
                self.devtest.check(want.is_some() && got == want, &format!("expect-fill {id}: terminal {got:?}, place {want:?}"));
            }
            // `dump-pane 3`: pane 3's screen, size, cursor and prompt marks, in the log.
            "dump-pane" => {
                if let Some(p) = arg.trim().parse::<u64>().ok().and_then(|id| self.panes.get(&id)) {
                    let text = screen_text(&p.shared);
                    let (cols, rows, cursor, history) = {
                        use tc_term::alacritty_terminal::grid::Dimensions;
                        let term = p.shared.term.lock();
                        (term.columns(), term.screen_lines(), term.grid().cursor.point, term.grid().history_size())
                    };
                    let prompt = p.shared.prompt.lock();
                    eprintln!(
                        "DEVTEST DUMP pane {arg}: {cols}x{rows} cursor {cursor:?} history {history} at_prompt {} redraw {:?} start {:?} input {:?} resizes {}\n{text}\n---- end",
                        prompt.at_prompt, prompt.redraw, prompt.start, prompt.input, p.resizes
                    );
                }
            }
            // `expect-resizes 3 0`: how often pane 3's PTY was resized.
            "expect-resizes" => {
                let (pane, n) = arg.trim().split_once(' ').unwrap_or((arg.trim(), "0"));
                let got = pane.parse::<u64>().ok().and_then(|id| self.panes.get(&id)).map(|p| p.resizes);
                self.devtest.check(got == n.parse().ok(), &format!("expect-resizes {arg} (got {got:?})"));
            }
            // `expect-width <widget> <min> <max>`: a widget's width, in points.
            "expect-width" => {
                let mut it = arg.split_whitespace();
                let (name, lo, hi) = (it.next().unwrap_or(""), it.next(), it.next());
                let (lo, hi): (f32, f32) = (
                    lo.and_then(|v| v.parse().ok()).unwrap_or(0.0),
                    hi.and_then(|v| v.parse().ok()).unwrap_or(f32::MAX),
                );
                let w = devtest::rect_of(name).map(|r| r.width());
                self.devtest.check(
                    w.is_some_and(|w| (lo..=hi).contains(&w)),
                    &format!("expect-width {name} in {lo}..{hi}: {w:?}"),
                );
            }
            // Compare the actual on-screen bounds across changes to a dialog.
            "remember-rects" | "expect-same-rects" => {
                for name in arg.split_whitespace() {
                    let id = egui::Id::new(("devtest-rect", name));
                    let current = devtest::rect_of(name).filter(|_| devtest::shown(name));
                    if cmd == "remember-rects" && let Some(rect) = current {
                        ctx.data_mut(|d| d.insert_temp(id, rect));
                    }
                    let saved = ctx.data(|d| d.get_temp::<egui::Rect>(id));
                    self.devtest.check(current.is_some() && current == saved,
                        &format!("{cmd} {name}: {current:?} (baseline {saved:?})"));
                }
            }
            "expect-rect" => {
                let found = devtest::rect_of(arg.trim()).is_some();
                self.devtest.check(found, &format!("expect-rect {arg}"));
            }
            // `expect-editor-min-pct 60`: the Code Editor stage covers at least N% of workspace width.
            "expect-editor-min-pct" => {
                let min_pct: f32 = arg.trim().parse().unwrap_or(60.0);
                let stage_w = devtest::rect_of("editor-stage").map(|r| r.width());
                let body_w = self.last_full_body.map(|r| r.width());
                let pct = stage_w.zip(body_w).filter(|(_, b)| *b > 1.0).map(|(s, b)| (s / b) * 100.0);
                self.devtest.check(
                    pct.is_some_and(|p| p >= min_pct),
                    &format!("expect-editor-min-pct {min_pct}% (got {pct:?})"),
                );
            }
            // `expect-view focus|grid|inbox|profiles|monitor|pairing`
            "expect-view" => {
                let got = match self.view {
                    tc_core::model::View::Focus => "focus",
                    tc_core::model::View::Grid => "grid",
                    tc_core::model::View::Inbox => "inbox",
                    tc_core::model::View::Automations => "automations",
                    tc_core::model::View::Profiles => "profiles",
                    tc_core::model::View::Monitor => "monitor",
                    tc_core::model::View::Pairing => "pairing",
                };
                self.devtest.check(got == arg.trim(), &format!("expect-view {arg} (got {got})"));
            }
            // `expect-automation-run <name>|<index>|<status>[|<title part>]`: the run at <index>
            // of the history (0 = latest) has <status>, and its summary title has <title part>.
            "expect-automation-run" => {
                let parts: Vec<&str> = arg.split('|').map(str::trim).collect();
                let (name, ix, want) = (parts.first().copied().unwrap_or(""), parts.get(1).and_then(|x| x.parse::<usize>().ok()).unwrap_or(0), parts.get(2).copied().unwrap_or(""));
                let run = self.automations.iter().find(|a| a.name == name).and_then(|a| a.runs.get(ix));
                let got = run.map(|r| (automation_status_word(r.status), r.summary_title.clone()));
                let ok = got.as_ref().is_some_and(|(st, title)| *st == want && parts.get(3).is_none_or(|t| title.contains(t)));
                self.devtest.check(ok, &format!("expect-automation-run {arg} (got {got:?})"));
            }
            // `expect-automation-selected <name>`: the Automations page shows <name>.
            "expect-automation-selected" => {
                let got = self
                    .automation_sel
                    .as_ref()
                    .and_then(|id| self.automations.iter().find(|a| a.id == *id))
                    .map(|a| a.name.clone());
                self.devtest.check(got.as_deref() == Some(arg.trim()), &format!("expect-automation-selected {arg} (got {got:?})"));
            }
            // `expect-automation-draft <worktree|project> <fresh|continue>`: the open editor's
            // workspace and session choices.
            "expect-automation-draft" => {
                let got = self.automation_draft.as_ref().map(|d| {
                    format!(
                        "{} {}",
                        if d.workspace_mode == crate::automations::WorkspaceMode::Worktree { "worktree" } else { "project" },
                        if d.session_mode == crate::automations::SessionMode::Continue { "continue" } else { "fresh" }
                    )
                });
                self.devtest.check(got.as_deref() == Some(arg.trim()), &format!("expect-automation-draft {arg} (got {got:?})"));
            }
            // `automation-add <name>|<agent>|<live|bg>|<worktree|project>|<prompt>`: saves an
            // automation for the active project and runs it, as the editor's Save & run does
            // (`\n`, `\t` in the prompt; agent `shell` for a shell command). For screens too
            // small for the editor (the Windows test machine's 800×600).
            "automation-add" => {
                let parts: Vec<&str> = arg.splitn(5, '|').collect();
                let project = self.active.and_then(|id| self.project(id)).map(|p| (p.path.clone(), p.name.clone()));
                if let ([name, agent, exec, ws, prompt], Some((path, pname))) = (parts.as_slice(), project) {
                    let mut d = crate::automations::AutomationDraft::new_for(path, pname);
                    d.name = name.trim().to_string();
                    d.agent = if agent.trim() == "shell" {
                        AgentKind::Custom
                    } else {
                        AgentKind::from_slug(agent.trim()).unwrap_or(AgentKind::Claude)
                    };
                    d.execution_mode = if exec.trim() == "bg" {
                        crate::automations::ExecutionMode::Background
                    } else {
                        crate::automations::ExecutionMode::LiveSession
                    };
                    d.workspace_mode = if ws.trim() == "project" {
                        crate::automations::WorkspaceMode::ProjectDir
                    } else {
                        crate::automations::WorkspaceMode::Worktree
                    };
                    d.prompt = devtest::unescape(prompt);
                    if let Err(e) = self.save_automation_draft(&d, true) {
                        self.devtest.check(false, &format!("automation-add {name}: {e}"));
                    }
                } else {
                    self.devtest.check(false, &format!("automation-add needs 5 fields and an active project: {arg}"));
                }
            }
            // `close-run-tab <name>|<ix>`: closes the live tab of run <ix> (0: the latest) of
            // automation <name>, as the user may.
            "close-run-tab" => {
                let (name, ix) = arg.split_once('|').unwrap_or((arg.trim(), "0"));
                let ix: usize = ix.trim().parse().unwrap_or(0);
                let pane = self.automations.iter().find(|a| a.name == name.trim()).and_then(|a| a.runs.get(ix)).and_then(|r| r.live_pane);
                match pane.filter(|p| self.panes.contains_key(p)) {
                    Some(p) => self.close_pane(ctx, p),
                    None => self.devtest.check(false, &format!("close-run-tab {arg}: the run has no tab")),
                }
            }
            // `run-tab-input <name>|<ix>|<text>`: writes to the program in run <ix>'s tab, as the
            // user typing there (`\x03`: Ctrl-C).
            "run-tab-input" => {
                let mut parts = arg.splitn(3, '|');
                let (name, ix, text) = (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("0"), parts.next().unwrap_or(""));
                let ix: usize = ix.trim().parse().unwrap_or(0);
                let pane = self.automations.iter().find(|a| a.name == name).and_then(|a| a.runs.get(ix)).and_then(|r| r.live_pane);
                match pane.and_then(|id| self.panes.get_mut(&id)) {
                    Some(p) => p.input(devtest::unescape(text).into_bytes()),
                    None => self.devtest.check(false, &format!("run-tab-input {arg}: the run has no tab")),
                }
            }
            // `mark-pane`: remembers the focused pane.
            "mark-pane" => MARKED.with(|m| m.set(self.current_pane())),
            // `expect-marked <agent slug>`: the pane `mark-pane` remembered still runs that agent,
            // and is not the one in focus (nothing was started in it).
            "expect-marked" => {
                let marked = MARKED.with(std::cell::Cell::get);
                let runs = marked.and_then(|id| self.panes.get(&id)).and_then(|p| match &p.tracker.fg {
                    tc_core::status::Foreground::Program { agent: Some(a), .. } if p.alive() => Some(a.slug()),
                    _ => None,
                });
                let focused = self.current_pane();
                self.devtest.check(
                    runs == Some(arg.trim()) && focused != marked,
                    &format!("expect-marked {arg} (marked {marked:?} runs {runs:?}, focused {focused:?})"),
                );
            }
            // `expect-focused-marked`: the pane in focus is the one `mark-pane` remembered.
            "expect-focused-marked" => {
                let marked = MARKED.with(std::cell::Cell::get);
                let focused = self.current_pane();
                self.devtest.check(marked.is_some() && focused == marked, &format!("expect-focused-marked (marked {marked:?}, focused {focused:?})"));
            }
            // `expect-tab-count <n>`: the open project has n tabs.
            "expect-tab-count" => {
                let n = self.active_project().map(|p| p.tabs.len());
                self.devtest.check(n.map(|n| n.to_string()).as_deref() == Some(arg.trim()), &format!("expect-tab-count {arg} (got {n:?})"));
            }
            // `expect-session-named`: the focused pane is called (tab, sidebar, phone) what its
            // agent calls its conversation, read now from the agent's files; not its latest task.
            "expect-session-named" => {
                let Some((id, p)) = self.current_pane().and_then(|id| self.panes.get(&id).map(|p| (id, p))) else {
                    self.devtest.check(false, "expect-session-named: no pane");
                    return;
                };
                let agent = p.tracker.agent.or(p.last_agent);
                let profile = p.active_profile.clone().and_then(|x| self.profile_by_id(&x));
                let roots = crate::profiles::session_roots(profile.as_ref(), &crate::paths::home_dir(), crate::paths::data_dir());
                let want = agent.zip(p.agent_session.clone()).and_then(|(a, s)| tc_agent::sessions::title(a, &p.cwd, &roots, &s));
                let name = p.name();
                let sidebar = self.active.zip(self.active_project().map(|pr| pr.active_tab)).and_then(|(pid, tab)| self.session_row(pid, tab, id)).map(|r| r.title);
                let latest = p.task.clone();
                let steady = latest.as_deref().is_none_or(|t| p.first_task.as_deref() == Some(t) || name != t || want.as_deref() == Some(t));
                eprintln!("DEVTEST SESSION NAME pane {id}: name {name:?} agent's {want:?} sidebar {sidebar:?} first {:?} latest {latest:?}", p.first_task);
                self.devtest.check(
                    want.as_deref() == Some(name.as_str()) && sidebar.as_deref() == Some(name.as_str()) && steady,
                    &format!("expect-session-named (name {name:?}, agent's {want:?}, sidebar {sidebar:?}, latest task {latest:?})"),
                );
            }
            // `close-focused`: closes the focused terminal.
            "close-focused" => {
                if let Some(p) = self.current_pane() {
                    self.close_pane(ctx, p);
                }
            }
            // `automation-forget-conversation <name>|<ix>`: the run keeps no conversation id, as
            // runs recorded before 0.3.36 (Fresh ones) did not.
            "automation-forget-conversation" => {
                let (name, ix) = arg.split_once('|').unwrap_or((arg.trim(), "0"));
                let ix: usize = ix.trim().parse().unwrap_or(0);
                if let Some(r) = self.automations.iter_mut().find(|a| a.name == name.trim()).and_then(|a| a.runs.get_mut(ix)) {
                    r.session_id = None;
                }
            }
            // `expect-run-conversation <name>|<ix>`: run <ix> of automation <name> recorded its
            // conversation, and the focused terminal holds it (Open in Focus continued it).
            "expect-run-conversation" => {
                let (name, ix) = arg.split_once('|').unwrap_or((arg.trim(), "0"));
                let ix: usize = ix.trim().parse().unwrap_or(0);
                let run = self.automations.iter().find(|a| a.name == name.trim()).and_then(|a| a.runs.get(ix)).and_then(|r| r.session_id.clone());
                let pane = self.current_pane().and_then(|id| self.panes.get(&id)).and_then(|p| p.agent_session.clone());
                self.devtest.check(run.is_some() && run == pane, &format!("expect-run-conversation {arg} (run {run:?}, pane {pane:?})"));
            }
            // `automation-run <name>`: its schedule fires now (Run now is hidden while it runs).
            "automation-run" => {
                if let Some(id) = self.automations.iter().find(|a| a.name == arg.trim()).map(|a| a.id.clone()) {
                    self.start_automation_run(&id, crate::automations::RunTrigger::Scheduled);
                }
            }
            // `automation-overlap <name>|skip|queue|cancel`: sets an automation's overlap policy
            // (the editor's dropdown).
            "automation-overlap" => {
                let (name, policy) = arg.split_once('|').unwrap_or((arg.trim(), "skip"));
                if let Some(a) = self.automations.iter_mut().find(|a| a.name == name.trim()) {
                    a.overlap = match policy.trim() {
                        "queue" => crate::automations::OverlapPolicy::Queue,
                        "cancel" => crate::automations::OverlapPolicy::CancelPrevious,
                        _ => crate::automations::OverlapPolicy::Skip,
                    };
                }
            }
            "expect-automation-count" => {
                let want: usize = arg.trim().parse().unwrap_or(0);
                let got = self.automations.len();
                self.devtest.check(got == want, &format!("expect-automation-count {want} (got {got})"));
            }
            "expect-automation-alerts" => {
                let want: usize = arg.trim().parse().unwrap_or(0);
                let got = self.unreviewed_automation_alerts_count();
                self.devtest.check(got == want, &format!("expect-automation-alerts {want} (got {got})"));
            }
            "expect-automation-files" => {
                let (name, want_s) = arg.split_once('|').unwrap_or((arg.trim(), "0"));
                let want: usize = want_s.trim().parse().unwrap_or(0);
                let got = self
                    .automations
                    .iter()
                    .find(|a| a.name == name.trim())
                    .and_then(|a| a.latest_run())
                    .map(|r| r.files_changed);
                self.devtest.check(got == Some(want), &format!("expect-automation-files {arg} (got {got:?})"));
            }
            "expect-automation-enabled" => {
                let (name, want_s) = arg.split_once('|').unwrap_or((arg.trim(), "true"));
                let want = want_s.trim() == "true";
                let got = self.automations.iter().find(|a| a.name == name.trim()).map(|a| a.enabled);
                self.devtest.check(got == Some(want), &format!("expect-automation-enabled {arg} (got {got:?})"));
            }
            "expect-automation-live-pane" => {
                let name = arg.trim();
                let pane_id = self
                    .automations
                    .iter()
                    .find(|a| a.name == name)
                    .and_then(|a| a.latest_run())
                    .and_then(|r| r.live_pane);
                let live_proj = pane_id.and_then(|id| self.panes.get(&id)).map(|p| p.project);
                let now = Instant::now();
                let active = live_proj.is_some_and(|pid| {
                    let top = self.project(pid).and_then(|p| p.parent).unwrap_or(pid);
                    self.project_activity(pid, now) == crate::ui::grid::Activity::Active
                        || self.project_activity(top, now) == crate::ui::grid::Activity::Active
                });
                self.devtest.check(
                    pane_id.is_some() && live_proj.is_some() && active,
                    &format!("expect-automation-live-pane {name} (pane={pane_id:?}, proj={live_proj:?}, active={active})"),
                );
            }
            // `set-failover auto|manual`: switch failover mode for E2E verification.
            "set-failover" => {
                self.settings.failover.mode = if arg.trim() == "auto" {
                    tc_core::model::FailoverMode::Auto
                } else {
                    tc_core::model::FailoverMode::Manual
                };
                self.settings_changed();
            }
            // `trigger-limit <profile_id>`: simulate rate-limit output on the current pane.
            "trigger-limit" => {
                if let Some(pid) = self.current_pane() {
                    let prof = arg.trim();
                    if let Some(p) = self.panes.get_mut(&pid) {
                        p.active_profile = Some(if prof.is_empty() { "claude1".into() } else { prof.into() });
                        p.tracker.agent = Some(AgentKind::Claude);
                    }
                    if let Some(hit) = crate::profiles::detect_rate_limit("Error 429: usage limit reached. Please retry after 15 minutes.") {
                        self.handle_rate_limit(ctx, pid, hit);
                    }
                }
            }
            // `expect-companion-url <file>`: writes the active pairing URL & token JSON to `<file>`.
            "expect-companion-url" => {
                let ok = if let Some(srv) = &self.companion {
                    let payload = serde_json::json!({
                        "port": srv.port,
                        "token": srv.pair_token(),
                        "url": srv.pairing_url(&self.settings.companion.tunnel_url),
                        "relay_endpoint": srv.relay_endpoint(),
                    });
                    std::fs::write(arg.trim(), payload.to_string()).is_ok()
                } else {
                    false
                };
                self.devtest.check(ok, &format!("expect-companion-url {arg}"));
            }
            // `expect-typing g1`: the Grid tile taking the keyboard belongs to this project.
            "expect-typing" => {
                let got = self
                    .grid_focus
                    .and_then(|id| self.panes.get(&id))
                    .and_then(|p| self.project(p.project))
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.devtest.check(got == arg.trim(), &format!("expect-typing {arg} (got {got:?})"));
            }
            // `expect-screen-count alpha % 2`: lines of the current pane's screen containing the
            // text (a prompt left behind by a resize would add one).
            "expect-screen-count" => {
                let (text, n) = arg.trim().rsplit_once(' ').unwrap_or((arg.trim(), "0"));
                let screen = self.current_screen();
                let got = screen.lines().filter(|l| l.contains(text)).count();
                self.devtest.check(
                    got.to_string() == n,
                    &format!("expect-screen-count {arg} (got {got}; screen {screen:?})"),
                );
            }
            // `expect-no-line %`: no line of the current pane's screen is just this text.
            "expect-no-line" => {
                let screen = self.current_screen();
                let found = screen.lines().any(|l| l.trim() == arg.trim());
                self.devtest.check(!found, &format!("expect-no-line {arg} (screen {screen:?})"));
            }
            // The editor's colouring memory, let go now (as a minute after it was hidden).
            "free-editor" => self.free_editor_memory(),
            // Drawn (or not) in the last frame.
            "expect-shown" => self.devtest.check(devtest::shown(arg.trim()), &format!("expect-shown {arg}")),
            #[cfg(target_os = "macos")]
            "expect-playing" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                if let Some(view) = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()) {
                    let body = "const m = document.querySelector('video,audio'); \
                        if (!m || m.error || m.readyState < 2) return 'not ready'; \
                        const t = m.currentTime; await new Promise(r => setTimeout(r, 200)); \
                        return m.currentTime > t && m.duration > 0 ? 'playing' : 'stopped';";
                    crate::browser::run_js(view, body, |result| {
                        let status = if result.as_deref() == Ok("playing") { "PASS" } else { "FAIL" };
                        eprintln!("DEVTEST {status}: expect-playing {result:?}");
                    });
                } else {
                    self.devtest.check(false, "expect-playing: no front page");
                }
            }
            // `web-shot NAME`: the open project's browser page as it shows (its own picture:
            // web views are not in egui's screenshot), into the shot folder.
            "web-shot" => {
                let dir = std::env::var("TERNARYCODE_SHOT_DIR").unwrap_or_else(|_| ".".into());
                let path = format!("{dir}/{}.png", arg.trim());
                let front = self.active_project().and_then(|p| p.panel.front);
                match front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()) {
                    Some(v) => {
                        crate::browser::snapshot_at(v, None, move |png| {
                            let ok = png.is_some_and(|d| std::fs::write(&path, d).is_ok());
                            eprintln!("DEVTEST {}: web-shot {path}", if ok { "PASS" } else { "FAIL" });
                        });
                    }
                    None => self.devtest.check(false, "web-shot: no page"),
                }
            }
            // `window-shot NAME`: the app's window as it shows, pages' own windows over it included
            // (macOS, `browser_host`), into the shot folder.
            #[cfg(target_os = "macos")]
            "window-shot" => {
                let dir = std::env::var("TERNARYCODE_SHOT_DIR").unwrap_or_else(|_| ".".into());
                let path = format!("{dir}/{}.png", arg.trim());
                let ok = crate::browser_host::window_picture().is_some_and(|png| std::fs::write(&path, png).is_ok());
                self.devtest.check(ok, &format!("window-shot {path}"));
            }
            // `web-click EXPR`: the user's click (through the window; on Windows and Linux a real
            // click of the system's web view, as an agent's) at the middle of the element a script
            // finds in the open project's front page (`document.querySelector('#go')`).
            "web-click" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                match front.and_then(|id| self.browsers.get(&id)).and_then(|b| Some((b.view.as_ref()?, b.placed?))) {
                    Some((v, placed)) => {
                        #[cfg(not(target_os = "macos"))]
                        let page = crate::browser::web_view_of(v);
                        let body = format!("const el = ({}); if (!el) return ''; el.scrollIntoView({{block: 'center'}}); const r = el.getBoundingClientRect(); return JSON.stringify([r.left + r.width / 2, r.top + r.height / 2]);", arg.trim());
                        let what = arg.trim().to_string();
                        crate::browser::run_js(v, &body, move |out| {
                            let at: Option<(f32, f32)> = out.ok().and_then(|s| serde_json::from_str(&s).ok());
                            match at {
                                Some((x, y)) => {
                                    eprintln!("DEVTEST LOG: web-click {what} at {x},{y}");
                                    #[cfg(target_os = "macos")]
                                    devtest::click(placed.min + egui::vec2(x, y), 1, false);
                                    #[cfg(not(target_os = "macos"))]
                                    {
                                        let _ = placed;
                                        crate::browser_input::click(&page, f64::from(x), f64::from(y), 1);
                                    }
                                }
                                None => eprintln!("DEVTEST FAIL: web-click {what}: not found"),
                            }
                        });
                    }
                    None => self.devtest.check(false, "web-click: no page"),
                }
            }
            // `expect-page-focus yes|no|front|other`: the user types in a page (`yes`), in the
            // app (`no`), in the open project's front page, or in another page.
            "expect-page-focus" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let got = match self.browser_focus {
                    None => "no",
                    Some(id) if Some(id) == front => "front",
                    Some(_) => "other",
                };
                let ok = match arg.trim() {
                    "yes" => got != "no",
                    want => got == want,
                };
                self.devtest.check(ok, &format!("expect-page-focus {arg} (got {got})"));
            }
            // `expect-looked-at yes|no`: the app counts as in use (its title bar and the focused
            // pane look so), as while the user types in a page.
            "expect-looked-at" => {
                let got = self.window_focused;
                self.devtest.check(got == (arg.trim() == "yes"), &format!("expect-looked-at {arg} (got {got})"));
            }
            // `expect-page-keyboard yes|no`: the open project's front page has the window's keyboard.
            "expect-page-keyboard" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                let has = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()).is_some_and(crate::browser::has_keyboard);
                self.devtest.check(has == (arg.trim() == "yes"), &format!("expect-page-keyboard {arg} (has: {has})"));
            }
            // `page-focus`: the open project's front page takes the keyboard (as a click on it does).
            "page-focus" => match self.active_project().and_then(|p| p.panel.front) {
                Some(id) => self.browser_focus_request = Some(id),
                None => self.devtest.check(false, "page-focus: no page"),
            },
            // `spawn CMD`: runs a command beside the app, not waited for (a tool that types into the
            // window as a person does: xdotool, SendKeys).
            "spawn" => {
                #[cfg(unix)]
                let started = std::process::Command::new("sh").arg("-c").arg(arg.trim()).spawn();
                #[cfg(windows)]
                let started = std::process::Command::new("powershell").args(["-NoProfile", "-Command", arg.trim()]).spawn();
                self.devtest.check(started.is_ok(), &format!("spawn {arg}"));
            }
            // `web-log EXPR`: what a script gives in the open project's front page, logged.
            "web-log" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                match front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()) {
                    Some(v) => {
                        let body = format!("try {{ return JSON.stringify(await ({})); }} catch (e) {{ return 'error: ' + e; }}", arg.trim());
                        crate::browser::run_js(v, &body, |out| eprintln!("DEVTEST LOG: web-log {out:?}"));
                    }
                    None => self.devtest.check(false, "web-log: no page"),
                }
            }
            // The window with the keyboard, logged (its title).
            #[cfg(target_os = "macos")]
            "log-key-window" => {
                let title = objc2::MainThreadMarker::new()
                    .and_then(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).keyWindow())
                    .map(|w| w.title().to_string());
                eprintln!("DEVTEST LOG: key window {title:?}");
            }
            // `page-find TEXT`: the open project's front page's find bar, looking for TEXT;
            // `page-find-next`, `page-find-prev`: the next match, the one before.
            "page-find" | "page-find-next" | "page-find-prev" => {
                match self.active_project().and_then(|p| p.panel.front) {
                    Some(id) => {
                        if cmd == "page-find" {
                            self.open_page_find(id);
                            if let Some(f) = self.browsers.get_mut(&id).and_then(|b| b.find.as_mut()) {
                                f.query = arg.trim().to_string();
                            }
                        }
                        self.find_in_page_step(id, match cmd { "page-find" => 0, "page-find-next" => 1, _ => -1 });
                    }
                    None => self.devtest.check(false, "page-find: no page"),
                }
            }
            // `page-zoom 1|-1|0`: the front page one step in, out, or back to 100%.
            "page-zoom" => match self.active_project().and_then(|p| p.panel.front) {
                Some(id) => self.zoom_page(id, arg.trim().parse().unwrap_or(0)),
                None => self.devtest.check(false, "page-zoom: no page"),
            },
            // `expect-page-zoom 1.1`: the front page is drawn at this zoom (WebKit's own).
            "expect-page-zoom" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                #[cfg(target_os = "macos")]
                let got = front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()).map(|v| {
                    // SAFETY: a plain WKWebView getter on the main thread.
                    unsafe { crate::browser::web_view_of(v).pageZoom() }
                });
                // The zoom the page was given (the system's web view keeps it).
                #[cfg(not(target_os = "macos"))]
                let got = front.and_then(|id| self.browsers.get(&id)).filter(|b| b.view.is_some()).map(|b| f64::from(b.zoom));
                let want: f64 = arg.trim().parse().unwrap_or(1.0);
                self.devtest.check(got.is_some_and(|z| (z - want).abs() < 0.01), &format!("expect-page-zoom {arg} (got {got:?})"));
            }
            // `page-print`: the front page's print sheet opens.
            "page-print" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                match front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()) {
                    Some(v) => crate::browser::print(v),
                    None => self.devtest.check(false, "page-print: no page"),
                }
            }
            // `page-inspect`: the front page's Web Inspector opens.
            "page-inspect" => {
                let front = self.active_project().and_then(|p| p.panel.front);
                match front.and_then(|id| self.browsers.get(&id)).and_then(|b| b.view.as_ref()) {
                    Some(v) => v.open_devtools(),
                    None => self.devtest.check(false, "page-inspect: no page"),
                }
            }
            // `popup-key SPEC`, `popup-keys TEXT`: keys sent to the window with the keyboard (a
            // pop-up), as typed.
            "popup-key" => devtest::key_in_key_window(arg.trim()),
            "popup-keys" => devtest::type_in_key_window(&devtest::unescape(arg)),
            // `popup-shot NAME`: the first pop-up's page as it shows, into the shot folder.
            #[cfg(target_os = "macos")]
            "popup-shot" => {
                let dir = std::env::var("TERNARYCODE_SHOT_DIR").unwrap_or_else(|_| ".".into());
                let path = format!("{dir}/{}.png", arg.trim());
                crate::browser_popup::snapshot_first(move |png| {
                    let ok = png.is_some_and(|d| std::fs::write(&path, d).is_ok());
                    eprintln!("DEVTEST {}: popup-shot {path}", if ok { "PASS" } else { "FAIL" });
                });
            }
            // `expect-web-placed`: each shown page's web view sits where its pane's page was
            // drawn (WebKit's frame against egui's rectangle, in points), and is visible.
            #[cfg(target_os = "macos")]
            "expect-web-placed" => {
                let zoom = ctx.zoom_factor();
                let mut ok = false;
                for b in self.browsers.values().filter(|b| b.shown) {
                    let (Some(v), Some(r)) = (b.view.as_ref(), b.placed) else { continue };
                    let Ok(got) = v.bounds() else { continue };
                    let pos = got.position.to_logical::<f64>(1.0);
                    let size = got.size.to_logical::<f64>(1.0);
                    let near = |a: f64, b: f32| (a - f64::from(b * zoom)).abs() < 1.5;
                    // AppKit counts y from the bottom of the window's content.
                    let flipped = ctx.content_rect().height() - r.bottom();
                    // The page's own window shows with the app's (in its Space, full screen too).
                    let on_screen = v.on_screen();
                    ok = on_screen && near(pos.x, r.left()) && (near(pos.y, r.top()) || near(pos.y, flipped)) && near(size.width, r.width()) && near(size.height, r.height());
                    eprintln!("DEVTEST LOG: web view {:?} {:?}, page {:?}, on screen {on_screen}", pos, size, r);
                }
                self.devtest.check(ok, "expect-web-placed");
            }
            // Windows, Linux: each shown page's web view was laid where its pane's page was drawn.
            #[cfg(not(target_os = "macos"))]
            "expect-web-placed" => {
                let mut ok = false;
                for b in self.browsers.values().filter(|b| b.shown) {
                    ok = b.view.is_some() && b.placed.is_some();
                    eprintln!("DEVTEST LOG: web view placed at {:?}", b.placed);
                }
                self.devtest.check(ok, "expect-web-placed");
            }
            // `expect-web-hidden`: no web view shows (something is drawn over the pages).
            // `fullscreen on|off`: the window goes full screen (its own Space) or back.
            "fullscreen" => ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(arg.trim() == "on")),
            "expect-web-hidden" => {
                let ok = !self.browsers.values().any(|b| b.shown);
                self.devtest.check(ok, "expect-web-hidden");
            }
            // `expect-above A B`: widget A is drawn higher up than widget B.
            "expect-above" => {
                let (a, b) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let ok = matches!((devtest::rect_of(a), devtest::rect_of(b.trim())), (Some(ra), Some(rb)) if ra.top() < rb.top());
                self.devtest.check(ok, &format!("expect-above {arg}"));
            }
            "expect-hidden" => self.devtest.check(!devtest::shown(arg.trim()), &format!("expect-hidden {arg}")),
            // How many panes have started their shell (the others sleep until shown).
            "expect-started" => {
                let started = self.panes.values().filter(|p| !p.dormant()).count();
                self.devtest.check(
                    started.to_string() == arg.trim(),
                    &format!("expect-started {arg} (got {started})"),
                );
            }
            "log-review" => {
                if let Some(r) = &self.review {
                    let v: Vec<String> = r.files.iter().map(|f| format!("{:?}:{}", f.kind, f.path)).collect();
                    eprintln!("DEVTEST REVIEW {:?} loading={} files={v:?} error={:?}", r.base, r.loading, r.error);
                }
            }
            // `expect-review BASE drawer|full`: what Review compares with, and where it is.
            "expect-review" => {
                let got = self.review.as_ref().map(|r| format!("{:?} {}", r.base, if r.expanded { "full" } else { "drawer" })).unwrap_or_else(|| "closed".into());
                self.devtest.check(got == arg.trim(), &format!("expect-review {arg} (got {got})"));
            }
            "expect-dialog" => {
                let open = self.dialog.is_some();
                self.devtest.check(open == (arg.trim() == "open"), &format!("expect-dialog {arg}"));
            }
            "shot" => {
                SHOT.with(|s| *s.borrow_mut() = Some(arg.trim().to_string()));
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            }
            "frames" => {
                let (n, label) = arg.trim().split_once(' ').unwrap_or((arg.trim(), ""));
                let n = n.parse().unwrap_or(200);
                FRAMES.with(|f| *f.borrow_mut() = Some((n, Vec::with_capacity(n), label.to_string())));
                ctx.request_repaint();
            }
            "explorer-reads" => {
                let reads: u64 = self.explorers.values().map(|e| e.reads).sum();
                eprintln!("DEVTEST EXPLORER-READS {arg}: {reads}");
            }
            "log" => eprintln!("DEVTEST LOG: {arg}"),
            // Simulate late replies for the *same* profile after switching away and back.
            "stale-usage" => {
                let profile_id = arg.trim().to_string();
                let snapshot = tc_agent::sessions::AgyQuotaSnapshot::default();
                let scan = self.agy_quota_scan_gen;
                let cache = crate::ade::agy_quota_cache_gen();
                for (scan_gen, cache_gen) in [(scan.wrapping_sub(1), cache), (scan, cache.wrapping_sub(1))] {
                    let _ = self.app_tx.send(crate::app::AppMsg::AgyQuotaUpdated {
                        scan_gen, cache_gen, profile_id: profile_id.clone(), email: None, snapshot: Ok(snapshot.clone()),
                    });
                }
                let _ = self.app_tx.send(crate::app::AppMsg::ProfileUsages(
                    self.usage_scan_gen.wrapping_sub(1), vec![(profile_id, tc_agent::sessions::ProfileUsageReport {
                        quota_groups: vec![Default::default()], quota_fetched_at_unix: Some(i64::MAX), ..Default::default()
                    })],
                ));
            }
            "expect-agy-profile" => {
                let mut ok = true;
                let mut id = arg.trim().to_string();
                let mut specs: Vec<&str> = Vec::new();
                if let Some((head, tail)) = arg.trim().split_once(' ') {
                    id = head.trim().to_string();
                    specs = tail.split_whitespace().collect();
                }
                let prof = self.profile_by_id(&id);
                let rt = self.profiles_rt.get(&id);
                let auth = prof.as_ref().map(|pr| {
                    rt.map(|r| self.effective_profile_auth(pr, r))
                        .unwrap_or_else(|| self.effective_profile_auth(pr, &Default::default()))
                });
                let saved = self.is_agy_profile_saved(&id);
                let active = self.is_agy_profile_active(&id);
                let email = rt.and_then(|r| r.usage.account_email.clone());
                let groups_n = rt.map(|r| r.usage.quota_groups.len()).unwrap_or(0);
                let conn = rt.and_then(|r| match &r.connection {
                    Some(crate::profiles::ConnectionTest::Ok(m)) => Some(format!("ok:{m}")),
                    Some(crate::profiles::ConnectionTest::Err(e)) => Some(format!("err:{e}")),
                    _ => None,
                });
                if prof.is_none() {
                    ok = false;
                }
                for tok in specs {
                    let matched = match tok.split_once('=') {
                        Some(("saved", v)) => saved == (v == "true"),
                        Some(("active", v)) => active == (v == "true"),
                        Some(("auth", "signed_in")) => auth == Some(crate::profiles::AuthStatus::SignedIn),
                        Some(("auth", "not_signed_in")) => auth == Some(crate::profiles::AuthStatus::NotSignedIn),
                        Some(("email", v)) => email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(v)),
                        Some(("groups", v)) => groups_n.to_string() == v,
                        Some(("conn", "ok")) => conn.as_deref().is_some_and(|c| c.starts_with("ok:")),
                        Some(("conn", "err")) => conn.as_deref().is_some_and(|c| c.starts_with("err:")),
                        _ => true,
                    };
                    if !matched {
                        ok = false;
                    }
                }
                self.devtest.check(
                    ok,
                    &format!(
                        "expect-agy-profile {arg:?} (saved={saved}, active={active}, auth={auth:?}, email={email:?}, groups={groups_n}, conn={conn:?})"
                    ),
                );
            }
            // `restart-in-place`: restarts as this same build the way an update does (the
            // programs in the panes keep running); the steps after it run in the new run.
            #[cfg(unix)]
            "restart-in-place" => {
                if let Ok(exe) = std::env::current_exe() {
                    self.restart_to = Some(exe);
                    ctx.request_repaint();
                }
            }
            "quit" => {
                eprintln!(
                    "DEVTEST DONE passed={} failed={}",
                    self.devtest.passed, self.devtest.failed
                );
                self.actions.push(Action::QuitNow);
            }
            other => self.devtest.check(false, &format!("unknown step {other}")),
        }
    }
}
