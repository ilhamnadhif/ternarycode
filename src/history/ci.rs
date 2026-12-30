//! A visible CI tab owns one read at a time. Keep selection by run ID, even
//! when newer runs arrive. Never display jobs under another run or remote.
use super::*;
use tc_git::ship::{Web, ci::{self, Jobs, Run}};

#[derive(Default)]
pub(crate) struct Monitor {
    pub remote: Option<Web>,
    pub runs: Vec<Run>,
    pub selected: Option<u64>,
    pub jobs: Jobs,
    pub loading: Option<u64>,
    pub error: Option<String>,
    pub signed_out: bool,
    pub updated: Option<Instant>,
    retry_at: Option<Instant>,
    jobs_due: bool,
    pub selection_expired: bool,
    backoff: bool,
}

pub enum Response {
    List(Vec<Run>),
    Jobs(Jobs),
}

impl Monitor {
    pub fn current(&self) -> Option<&Run> {
        self.runs.iter().find(|run| Some(run.id) == self.selected)
    }

    fn select(&mut self, id: Option<u64>) {
        if self.selected == id { return; }
        self.selected = id;
        self.selection_expired = false;
        self.jobs = Jobs::default();
        self.jobs_due = id.is_some();
    }

    pub(super) fn receive(&mut self, load: u64, id: Option<u64>, result: Result<Response,GhError>) {
        if self.loading != Some(load) { return; }
        self.loading = None;
        if id.is_some() && id != self.selected { return; }
        let now = Instant::now();
        self.error = None;
        self.signed_out = false;
        match result {
            Ok(Response::List(runs)) => {
                let previous = self.current().map(|r| (r.attempt, r.status.clone()));
                self.runs = runs;
                if self.current().is_none() {
                    let expired = self.selected.is_some() || self.selection_expired;
                    self.select(if expired { None } else { self.runs.first().map(|r| r.id) });
                    self.selection_expired = expired;
                }
                if self.selected.is_none() { self.jobs_due = false; }
                if let Some(run) = self.current() {
                    let changed = previous.as_ref().is_some_and(|(a,_)| *a != run.attempt);
                    let running = ci::active(&run.status);
                    if changed { self.jobs = Jobs::default(); }
                    self.jobs_due = self.jobs_due || changed || running || self.jobs.rows.is_empty()
                        || previous.is_some_and(|(_,s)| ci::active(&s)) || self.jobs.rows.iter().any(|j| ci::active(&j.status));
                }
            }
            Ok(Response::Jobs(jobs)) => self.jobs = jobs,
            Err(error) => {
                self.jobs_due = false;
                self.signed_out = matches!(error, GhError::SignedOut(_));
                self.backoff = matches!(&error, GhError::Failed(msg) if msg.contains("429") || msg.contains("rate limit"));
                self.error = Some(match error {
                    GhError::SignedOut(_) => t("Sign in to the forge CLI to read CI jobs."),
                    GhError::Failed(msg) if msg.contains("429") || msg.contains("rate limit") => t("Rate limited. Refresh will retry in a minute."),
                    GhError::Failed(msg) if msg.contains("403") || msg.contains("404") => t("Check project access and CI read permissions."),
                    _ => t("Could not refresh CI. Check the connection and CLI access."),
                }.into());
                self.retry_at = Some(now + Duration::from_secs(60));
                return;
            }
        }
        self.backoff = false;
        self.updated = Some(now);
        let busy = self.runs.iter().any(|r| ci::active(&r.status)) || self.jobs.rows.iter().any(|j| ci::active(&j.status));
        self.retry_at = Some(now + Duration::from_secs(if busy { 12 } else { 60 }));
    }
}

impl App {
    pub(crate) fn history_ci_poll(&mut self, select: Option<u64>, refresh: bool) {
        let Some(h) = self.history.as_mut().filter(|h| h.tab == HistoryTab::Ci) else { return };
        let Some(ship) = self.ship.get(&h.project) else { return };
        let remote = ship.facts.as_ref().and_then(|f| f.remote.as_ref()?.web.as_ref());
        let state = &mut h.ci;
        if state.remote.as_ref() != remote {
            *state = Monitor { remote: remote.cloned(), ..Default::default() };
        }
        let Some(web) = remote.cloned() else { return };
        let Some(cli) = crate::ship::cli_for(Some(&web), &ship.gh, &ship.glab).cloned() else { return };
        if let Some(id) = select && state.runs.iter().any(|r| r.id == id) {
            state.select(Some(id));
        }
        if state.loading.is_some() { return; }
        if (state.backoff || (!state.jobs_due && !refresh)) && let Some(at) = state.retry_at && at > Instant::now() {
            self.ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
            return;
        }
        let id = if state.jobs_due && !refresh { state.selected } else { None };
        state.jobs_due = id.is_none() && (refresh || state.error.is_some());
        let load = next_work();
        state.loading = Some(load);
        let root = ship.root.clone().unwrap_or_else(|| h.root.clone());
        let path = self.lsp.path_env.clone();
        let tx = self.app_tx.clone();
        let ctx = self.ctx.clone();
        self.rt.spawn_blocking(move || {
            let path = path.unwrap_or_else(tc_lsp::servers::user_path);
            let result = match id {
                Some(run) => ci::jobs(&cli,&root,&web,run,Some(&path)).map(Response::Jobs),
                None => ci::runs(&cli,&root,&web,Some(&path)).map(Response::List),
            };
            let _ = tx.send(AppMsg::History(HistoryMsg::Ci { load, id, result }));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_list_and_rate_limited_refresh_do_not_loop() {
        let mut m = Monitor { jobs_due:true, loading:Some(1), ..Default::default() };
        m.receive(1,None,Ok(Response::List(vec![])));
        assert!(!m.jobs_due && m.retry_at.is_some());
        m.loading = Some(2);
        m.jobs_due = true;
        m.receive(2,None,Err(GhError::Failed("HTTP 429".into())));
        assert!(m.backoff && !m.jobs_due && m.error.is_some());
    }

    #[test]
    fn sign_in_prompt_clears_after_retry_and_does_not_mask_denied_access() {
        let mut m = Monitor { loading: Some(1), ..Default::default() };
        m.receive(1, None, Err(GhError::SignedOut("login".into())));
        assert!(m.signed_out && !m.backoff);
        m.loading = Some(2);
        m.receive(2, None, Ok(Response::List(vec![])));
        assert!(!m.signed_out && m.error.is_none());
        m.loading = Some(3);
        m.receive(3, None, Err(GhError::Failed("403".into())));
        assert!(!m.signed_out && m.error.is_some());
    }

    #[test]
    fn late_jobs_never_replace_another_selection() {
        let mut monitor = Monitor { loading: Some(3), ..Default::default() };
        monitor.select(Some(5));
        monitor.receive(2, None, Err(GhError::Failed("stale".into())));
        assert_eq!(monitor.loading,Some(3));
        monitor.receive(3, Some(2), Err(GhError::Failed("stale".into())));
        assert!(monitor.error.is_none() && monitor.jobs_due);
        assert_eq!(monitor.selected,Some(5));
    }
}
