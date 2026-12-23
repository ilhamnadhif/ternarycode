//! Answers an agent's question in its pane, from the phone companion: the steps of
//! `agent_prompt::answer_steps`, one at a time against the live screen. The cursor is moved a
//! key at a time and the screen read again after each, so the answer lands on the chosen line
//! whatever the agent's own keys, and nothing is typed once the question is gone.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use eframe::egui;
use tc_core::PaneId;
use tc_core::agent::AgentKind;

use crate::agent_prompt::{self, AgentPrompt, Step};
use crate::app::App;
use crate::profiles::LogLevel;

/// A key, then this long for the agent to draw its answer before the screen is read again.
const AFTER_KEY: Duration = Duration::from_millis(110);
/// The longest a whole answer may take.
const MAX_ANSWER: Duration = Duration::from_secs(25);

pub(crate) struct WorkerGuard {
    pub parent: PaneId,
    pub generations: (u64, u64),
    pub group: i32,
    pub input_seq: u64,
}

pub struct AnswerJob {
    pub(crate) worker: Option<WorkerGuard>,
    prompt_id: String,
    guard: (u64, u64, i32),
    target: Option<usize>,
    echo: Option<String>,
    form_id: String,
    steps: VecDeque<Step>,
    next_at: Instant,
    deadline: Instant,
    step_since: Instant,
    /// Cursor moves made for the current `Goto`.
    moves: usize,
    /// The cursor where the last move started (to see it move).
    moved_from: Option<usize>,
    /// Keys still go to the question (until a `WaitGone`: then to the agent's prompt).
    in_prompt: bool,
    /// Since when the question has not been read from the screen (an agent redrawing it shows
    /// a frame without it): only a longer absence means it is gone.
    missing_since: Option<Instant>,
}

/// How long a question may be missing from the screen before an answer stops.
const MISSING_GRACE: Duration = Duration::from_millis(1500);

impl App {
    /// The agent in a pane, as far as it is known.
    pub fn pane_agent(&self, pane: PaneId) -> Option<AgentKind> {
        let p = self.panes.get(&pane)?;
        p.tracker
            .agent
            .or(p.last_agent)
            .or_else(|| p.preset.as_deref().and_then(AgentKind::from_slug))
            .filter(|a| matches!(a, AgentKind::Claude | AgentKind::Codex | AgentKind::Antigravity))
    }

    /// What the agent in `pane` asks now, from its screen.
    pub fn pane_prompt(&self, pane: PaneId) -> Option<AgentPrompt> {
        let p = self.panes.get(&pane)?;
        let (screen, cols) = p.screen_and_cols();
        agent_prompt::parse(self.pane_agent(pane), &screen, cols)
    }

    /// Starts answering the question in `pane` (`prompt_id`: the question the answer is for; an
    /// answer to a question no longer asked is dropped).
    #[allow(clippy::too_many_arguments)]
    pub fn start_answer(
        &mut self,
        ctx: &egui::Context,
        pane: PaneId,
        prompt_id: Option<(&str, Option<&str>)>,
        option: Option<usize>,
        text: Option<&str>,
        checked: Option<&[usize]>,
        cancel: bool,
    ) -> Result<(), String> {
        let prompt = self.pane_prompt(pane).ok_or("nothing is asked now")?;
        if prompt_id.is_some_and(|(id, form)| !prompt.answers(id, form)) {
            #[cfg(debug_assertions)]
            eprintln!("answer refused: asked {prompt_id:?}, screen has {} {}", prompt.id, serde_json::to_string(&prompt).unwrap_or_default());
            return Err("the question changed".into());
        }
        if self.answer_jobs.contains_key(&pane) {
            return Err("An answer is already in progress".into());
        }
        let p = &self.panes[&pane];
        let group = p.session.as_ref().and_then(|s| s.pty.foreground_pgid()).ok_or("No foreground process")?;
        let guard = (p.generation, p.input_seq, group);
        let steps = agent_prompt::answer_steps(&prompt, option, text, checked, cancel)?;
        let now = Instant::now();
        self.wake(ctx, pane);
        if let Some(p) = self.panes.get_mut(&pane) {
            p.remote_opened = true;
        }
        self.answer_jobs.insert(
            pane,
            AnswerJob {
                worker: None, guard, target: None, echo: None,
                prompt_id: prompt.id,
                form_id: prompt.form_id,
                steps: steps.into(),
                next_at: now,
                deadline: now + MAX_ANSWER,
                step_since: now,
                moves: 0,
                moved_from: None,
                in_prompt: true,
                missing_since: None,
            },
        );
        ctx.request_repaint();
        Ok(())
    }

    /// Runs the answers in progress, a step at a time.
    pub fn answer_jobs_tick(&mut self, ctx: &egui::Context) {
        if self.answer_jobs.is_empty() {
            return;
        }
        let now = Instant::now();
        let panes: Vec<PaneId> = self.answer_jobs.keys().copied().collect();
        let mut soonest: Option<Instant> = None;
        for pane in panes {
            let outcome = self.answer_step(pane, now);
            match outcome {
                Next::At(t) => soonest = Some(soonest.map_or(t, |s| s.min(t))),
                Next::Done => {
                    self.answer_jobs.remove(&pane);
                    self.push_companion_now();
                }
                Next::Failed(why) => {
                    #[cfg(debug_assertions)]
                    eprintln!("answer stopped on pane {pane}: {why}");
                    self.answer_jobs.remove(&pane);
                    self.push_agent_log(LogLevel::Warn, None, Some(pane), None, format!("Phone answer stopped: {why}"));
                    self.push_companion_now();
                }
            }
        }
        if let Some(t) = soonest {
            ctx.request_repaint_after(t.saturating_duration_since(now));
        }
    }

    fn answer_step(&mut self, pane: PaneId, now: Instant) -> Next {
        let Some(job) = self.answer_jobs.get(&pane) else { return Next::Done };
        if now >= job.deadline {
            return Next::Failed("took too long".into());
        }
        if now < job.next_at {
            return Next::At(job.next_at);
        }
        let Some(step) = job.steps.front().cloned() else { return Next::Done };
        if !self.panes.get(&pane).is_some_and(crate::pane::Pane::alive) {
            return Next::Failed("the pane closed".into());
        }
        let prompt = self.pane_prompt(pane);
        let p = &self.panes[&pane];
        let tail = p.screen_tail(6);
        let composer = |text: &str| tail.lines().any(|l| {
            let l = l.trim();
            l.strip_prefix(['❯', '>', '›']).is_some_and(|s| s.trim() == text)
                || text.is_empty() && l == "› Ask Codex to do anything"
        });
        if (p.generation, p.input_seq) != (job.guard.0, job.guard.1)
            || p.session.as_ref().and_then(|s| s.pty.foreground_pgid()) != Some(job.guard.2)
            || !self.pane_agent(pane).is_some_and(|a| p.switch_agent_in_foreground(a))
            || !job.in_prompt && (prompt.is_some() || matches!(step, Step::Keys(_) | Step::Type(_)) && !composer(job.echo.as_deref().unwrap_or("")))
            || job.in_prompt && matches!(step, Step::Type(_) | Step::Keys(_))
                && prompt.as_ref().is_some_and(|q| job.target.is_some_and(|i| i != q.selected))
        { return Next::Failed("Input changed".into()); }
        if let Some(guard) = &job.worker
            && (self.team.link(pane).is_none_or(|l| l.parent != guard.parent || self.panes[&pane].agent_foreground_group(l.provider) != Some(guard.group))
                || self.panes.get(&guard.parent).is_none_or(|p| !p.is_live() || p.generation != guard.generations.0)
                || self.panes[&pane].generation != guard.generations.1 || self.panes[&pane].input_seq != guard.input_seq
                || prompt.as_ref().is_some_and(|p| p.kind != agent_prompt::PromptKind::Question || p.id != job.prompt_id))
        {
            return Next::Failed("the worker or question changed".into());
        }
        // A step that needs the question, while it is not read: wait a moment for it.
        let needs_prompt = matches!(step, Step::Goto(_)) || (job.in_prompt && matches!(step, Step::Keys(_) | Step::Type(_)));
        if needs_prompt && prompt.is_none() {
            let since = job.missing_since.unwrap_or(now);
            if let Some(j) = self.answer_jobs.get_mut(&pane) {
                j.missing_since = Some(since);
                if now.duration_since(since) < MISSING_GRACE {
                    j.next_at = now + Duration::from_millis(80);
                    return Next::At(j.next_at);
                }
            }
        } else if prompt.is_some()
            && let Some(j) = self.answer_jobs.get_mut(&pane)
        {
            j.missing_since = None;
        }
        let Some(job) = self.answer_jobs.get(&pane) else { return Next::Done };
        let input = |app: &mut App, bytes: &[u8]| {
            if let Some(p) = app.panes.get_mut(&pane) {
                p.input(bytes.to_vec());
                app.answer_jobs.get_mut(&pane).unwrap().guard.1 = p.input_seq;
                if let Some(guard) = app.answer_jobs.get_mut(&pane).and_then(|j| j.worker.as_mut()) {
                    guard.input_seq = p.input_seq;
                }
            }
        };
        let job_prompt_id = job.prompt_id.clone();
        let job_form_id = job.form_id.clone();
        let since = job.step_since;
        let (moves, moved_from, in_prompt) = (job.moves, job.moved_from, job.in_prompt);
        let mut advance = true;
        let mut wait = Duration::ZERO;
        match step {
            Step::Goto(target) => {
                let Some(p) = prompt else { return Next::Failed("the question is gone".into()) };
                if !p.answers(&job_prompt_id, Some(&job_form_id)) {
                    return Next::Failed("the question changed".into());
                }
                if p.selected == target {
                    self.answer_jobs.get_mut(&pane).unwrap().target = Some(target);
                } else if moves > p.options.len() + 4 {
                    return Next::Failed(format!("the cursor did not reach option {}", target + 1));
                } else if moved_from == Some(p.selected) && now.duration_since(since) < Duration::from_millis(900) {
                    // The last key has not shown yet.
                    advance = false;
                    wait = Duration::from_millis(40);
                } else {
                    let key = if p.selected < target { agent_prompt::DOWN } else { agent_prompt::UP };
                    input(self, key);
                    if let Some(j) = self.answer_jobs.get_mut(&pane) {
                        j.moves += 1;
                        j.moved_from = Some(p.selected);
                        j.step_since = now;
                    }
                    advance = false;
                    wait = AFTER_KEY;
                }
            }
            Step::Keys(bytes) => {
                if in_prompt {
                    let Some(p) = prompt.as_ref() else {
                        // Keys meant for the question would go to the agent's prompt.
                        return Next::Failed("the question is gone".into());
                    };
                    if !p.answers(&job_prompt_id, Some(&job_form_id)) {
                        return Next::Failed("the question changed".into());
                    }
                }
                if bytes == agent_prompt::ENTER
                    && let Some(p) = self.panes.get_mut(&pane)
                {
                    p.entered(now);
                }
                input(self, &bytes);
                wait = AFTER_KEY;
            }
            Step::Type(text) => {
                if in_prompt {
                    let Some(p) = prompt.as_ref() else {
                        return Next::Failed("the question is gone".into());
                    };
                    if !p.answers(&job_prompt_id, Some(&job_form_id)) {
                        return Next::Failed("the question changed".into());
                    }
                }
                if let Some(mut q) = prompt.filter(|q| q.agent.as_deref() == Some("claude")) {
                    let o = &mut q.options[q.selected];
                    o.label = text.clone();
                    o.role = agent_prompt::OptionRole::Neutral;
                    if let Some(q) = agent_prompt::finish(q) {
                        self.answer_jobs.get_mut(&pane).unwrap().prompt_id = q.id;
                    }
                }
                self.answer_jobs.get_mut(&pane).unwrap().echo = Some(text.clone());
                input(self, text.as_bytes());
                wait = Duration::from_millis(60);
            }
            Step::Pause(ms) => wait = Duration::from_millis(ms),
            Step::WaitGone(ms) => {
                let gone = prompt.is_none() && composer("");
                if !gone && now.duration_since(since) < Duration::from_millis(ms) {
                    advance = false;
                    wait = Duration::from_millis(60);
                } else if !gone {
                    return Next::Failed("the question stayed".into());
                } else if let Some(j) = self.answer_jobs.get_mut(&pane) {
                    j.in_prompt = false;
                }
            }
            Step::WaitInput(ms) => {
                let open = prompt.as_ref().is_some_and(|p| p.input.is_some());
                if !open && now.duration_since(since) < Duration::from_millis(ms) {
                    advance = false;
                    wait = Duration::from_millis(60);
                } else if !open {
                    return Next::Failed("the answer field did not open".into());
                }
            }
        }
        let Some(job) = self.answer_jobs.get_mut(&pane) else { return Next::Done };
        if advance {
            job.steps.pop_front();
            job.step_since = now;
            job.moves = 0;
            job.moved_from = None;
        }
        let Some(job) = self.answer_jobs.get_mut(&pane) else { return Next::Done };
        if job.steps.is_empty() {
            return Next::Done;
        }
        job.next_at = now + wait;
        Next::At(job.next_at)
    }
}

enum Next {
    At(Instant),
    Done,
    Failed(String),
}
