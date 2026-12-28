//! Planning, local completion gates and application-wide limits. A task may
//! describe evidence but can never supply a command for the host to run.
use super::*;
use std::path::{Component, Path};
use tc_core::model::DelegationSettings;

#[derive(Default, Clone, Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Requirements {
    files: Vec<String>,
    report_contains: Option<String>,
    pub(super) changes: bool,
}

impl Requirements {
    pub(super) fn redact(&mut self, secrets: &[String]) {
        for s in self.files.iter_mut().chain(self.report_contains.iter_mut()) {
            *s = profiles::redact_secrets(s,secrets);
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.files.len() <= 16 && self.files.iter().all(|name| {
            !name.is_empty() && name.len() <= 500 && !name.contains(['\\', ':']) && !name.chars().any(char::is_control)
                && Path::new(name).components().all(|part| matches!(part, Component::Normal(s) if !s.eq_ignore_ascii_case(".git")))
        }) && self.report_contains.as_deref().is_none_or(|s| !s.trim().is_empty() && s.len() <= 256)
    }

    pub(super) fn enabled(&self) -> bool {
        !self.files.is_empty() || self.changes || self.report_contains.is_some()
    }

    fn check(&self, cwd: &Path, start: Option<&str>, report: &str) -> Result<(),String> {
        if !self.valid() || report.trim().is_empty() || self.report_contains.as_ref().is_some_and(|s| !report.contains(s)) {
            return Err(t("The report did not satisfy the task requirements.").into());
        }
        for name in &self.files {
            let mut path = cwd.to_path_buf();
            for part in Path::new(name).components() {
                path.push(part);
                if !path.symlink_metadata().is_ok_and(|m| !m.is_symlink()) {
                    return Err(tf("Missing or linked result file · {}", &[name]));
                }
            }
            if !path.metadata().is_ok_and(|m| m.is_file() && m.len() > 0) {
                return Err(tf("Expected a nonempty result file · {}", &[name]));
            }
        }
        if self.changes {
            let base = start.ok_or(t("Change verification needs a dedicated worktree."))?;
            if tc_git::worktree::touched(cwd, base)?.is_empty() {
                return Err(t("No changes found in the task worktree.").into());
            }
        }
        Ok(())
    }
}

impl App {
    pub(super) fn verify_reports(&mut self, ctx: &egui::Context) {
        use tokio::sync::oneshot;
        let mut finished = Vec::new();
        self.team.checking.retain(|id,_| self.team.workers.get(id).is_some_and(|w| w.state == "verifying"));
        for (&id,w) in &self.team.workers {
            if w.state != "verifying" { continue; }
            let Some(c) = self.chats.get(&id) else { continue };
            if c.last_error.is_some() || w.mismatch() || self.panes.get(&id).is_some_and(|p| p.rate_limit.as_ref().is_some_and(|b| b.auto_switched_to.is_none())) {
                finished.push((id,Err(t("The provider did not finish successfully.").into())));
                continue;
            }
            if c.turn_state != tc_chat::TurnState::Idle || c.pending_approval.is_some() || c.pending_question.is_some() { continue; }
            if let Some(rx) = self.team.checking.get_mut(&id) {
                match rx.try_recv() {
                    Ok(result) => finished.push((id,result)),
                    Err(oneshot::error::TryRecvError::Empty) => {}
                    Err(_) => finished.push((id,Err(t("Result check interrupted.").into()))),
                }
                continue;
            }
            let Some(pane) = self.panes.get(&id) else { continue };
            let report = w.report.clone().unwrap_or_default();
            let check = w.job.verify.clone();
            let cwd = pane.cwd.clone();
            let start = w.checkout.as_ref().map(|wt| wt.start.clone());
            if !check.enabled() && !report.trim().is_empty() {
                finished.push((id,Ok(())));
                continue;
            }
            let (tx,rx) = oneshot::channel();
            self.team.checking.insert(id,rx);
            let ctx = ctx.clone();
            self.rt.spawn_blocking(move || {
                let _ = tx.send(check.check(&cwd,start.as_deref(),&report));
                ctx.request_repaint();
            });
        }
        if finished.is_empty() { return; }
        for (id,result) in finished {
            self.team.checking.remove(&id);
            let w = self.team.workers.get_mut(&id).unwrap();
            w.job.issue = result.err();
            let state = if w.job.issue.is_some() { "blocked" } else { "done" };
            self.team.update(id,state,None,None);
        }
        self.save_now();
        ctx.request_repaint();
    }
}

pub(super) fn classify(prompt: &str) -> &'static str {
    let text = prompt.to_lowercase();
    let any = |patterns: &[&str]| patterns.iter().any(|s| text.contains(s));
    if any(&["review","audit","inspect","tinjau","periksa","regression"]) { "review" }
    else if any(&["implement","fix ","refactor","migrat","build ","create ","perbaiki","buat ","tambah","ubah ","kerjakan","debug"]) { "implementation" }
    else if prompt.len() > 600 || any(&["research","investigate","analys","compare","riset","analisis","bandingkan","telusuri"]) { "research" }
    else { "simple" }
}

impl Task {
    // Only infer a more restrictive mode. A route by itself never grants write access.
    pub(super) fn resolve_sandbox(&mut self, agent: AgentKind, parent: Option<&str>) -> Result<(), String> {
        if agent == AgentKind::Codex {
            let plan = parent.is_some_and(|v| v.eq_ignore_ascii_case("plan"));
            if plan || (self.sandbox == Sandbox::Inherit && !self.verify.changes && self.inspection_only()) {
                self.sandbox = Sandbox::ReadOnly;
            }
        }
        if self.sandbox == Sandbox::ReadOnly && self.verify.changes {
            return Err("Read-only agents cannot satisfy a Git change requirement.".into());
        }
        Ok(())
    }

    fn inspection_only(&self) -> bool {
        if self.prompt.trim().is_empty() || self.route.as_deref() == Some("implementation") { return false; }
        let text = self.prompt.trim().to_lowercase();
        let first = text.split(|c: char| !c.is_alphanumeric())
            .find(|s| !matches!(*s, "" | "please" | "tolong" | "coba" | "anda"));
        let inspect = matches!(self.route.as_deref(), Some("review" | "research"))
            || matches!(first, Some("review" | "audit" | "inspect" | "investigate" | "research"
                | "analisis" | "telusuri" | "tinjau" | "riset" | "periksa" | "cek" | "analyze" | "analyse"))
            || ["read-only", "read only", "hanya baca", "do not edit", "tanpa mengubah"].iter().any(|s| text.contains(s));
        if !inspect { return false; }
        // Mixed audit + implementation needs an isolated checkout.
        let positive = ["do not edit", "do not change", "do not modify", "do not write", "do not fix",
            "jangan ubah", "jangan edit", "jangan perbaiki", "tanpa mengubah", "tanpa edit"]
            .iter().fold(text, |s, phrase| s.replace(phrase, ""));
        !positive.split(|c: char| !c.is_alphanumeric()).any(|word| matches!(word,
            "fix" | "patch" | "edit" | "update" | "change" | "modify" | "implement" | "add" | "create" | "write" |
            "refactor" | "delete" | "remove" | "install" | "build" | "apply" | "migrate" | "rename" | "replace" |
            "perbaiki" | "benahi" | "buat" | "buatkan" | "tambahkan" | "tambah" | "ubah" | "hapus" | "terapkan" |
            "implementasikan" | "implementasi" | "tulis" | "ganti" | "rapikan" | "simpan" | "repair" |
            "perbaikan" | "buatlah" | "bikin" | "bikinkan" | "ubahin" | "tambahkanlah" | "rapihin" |
            "correct" | "resolve" | "commit" | "deploy" | "generate" | "writeup" | "revisi" | "betulkan"))
    }

    pub(super) fn estimate(&self, limits: &DelegationSettings) -> (u64,Option<f64>) {
        let allowance = match self.route.as_deref().unwrap_or_else(|| classify(&self.prompt)) {
            "simple" => 2000, "research" => 8000, "review" => 12000, _ => 16000,
        };
        let tokens = if self.prompt.trim().is_empty() { 0 }
            else { self.expected_tokens.unwrap_or((self.prompt.len() as u64).div_ceil(3) + allowance) };
        (tokens,self.budget.rate(limits).map(|n| n * tokens as f64 / 1_000_000.0))
    }
}

impl Team {
    pub(crate) fn over_daily(&self, limits: &DelegationSettings) -> bool {
        limits.daily_usd > 0.0 && self.usage.usd >= limits.daily_usd
    }

    pub(crate) fn dependencies(&self,id: PaneId) -> Vec<PaneId> {
        self.workers.get(&id).map(|w| w.job.dependencies.clone()).unwrap_or_default()
    }
}

/// Expand before validation, model discovery checks, or checkout allocation.
pub(super) fn expand(args: &Value, settings: &DelegationSettings) -> Result<Value,String> {
    let Some(template) = args.get("template") else { return Ok(args.clone()) };
    let name = template.as_str().ok_or("Invalid template.")?;
    let input = args["input"].as_str().filter(|s| !s.trim().is_empty() && valid_prompt(s)).ok_or("Supply template input.")?;
    if args.get("tasks").is_some() { return Err("Choose tasks or a template.".into()); }
    let mut steps = match name {
        "double-review" => vec![
            json!({"title":"Correctness","prompt":"Review correctness and missing tests for {{input}}. Report evidence. Do not edit files.","route":"review"}),
            json!({"title":"Compatibility","prompt":"Check compatibility and regressions for {{input}}. Do not edit files.","route":"review"}),
            json!({"title":"Synthesis","prompt":"Reconcile both reviews of {{input}}. Rank supported findings. Do not edit files.","route":"research","depends_on":[1,2]})],
        "investigate" => vec![
            json!({"title":"Locate","prompt":"Locate relevant code for {{input}}. Report file paths. Do not edit files.","route":"simple"}),
            json!({"title":"Investigate","prompt":"Investigate {{input}} using the reported paths and suggest a fix. Do not edit files.","route":"research","depends_on":[1]})],
        _ => settings.templates.get(name).cloned().ok_or("Unknown delegation template.")?,
    };
    for step in &mut steps {
        let row = step.as_object_mut().ok_or("Invalid template task.")?;
        // Older saved templates can contain the retired token cap.
        if let Some(budget) = row.get_mut("budget").and_then(Value::as_object_mut) {
            budget.remove("tokens");
        }
        let text = row.get("prompt").and_then(Value::as_str).ok_or("Missing template prompt.")?.replace("{{input}}", input);
        row.insert("prompt".into(),json!(text));
        if args.get("model").is_some() { row.remove("route"); }
        if args["provider"] == "codex" && matches!(name,"double-review" | "investigate") {
            row.insert("sandbox".into(),json!("read_only"));
        }
    }
    let mut expanded = args.clone();
    let fields = expanded.as_object_mut().unwrap();
    fields.remove("template");
    fields.remove("input");
    fields.insert("tasks".into(),json!(steps));
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_and_preview_are_local_and_do_not_invent_prices() {
        assert_eq!(classify("Perbaiki pengaturannya"),"implementation");
        assert_eq!(classify("Audit the changes"),"review");
        assert_eq!(classify("Compare these alternatives"),"research");
        assert_eq!(classify("Count lines"),"simple");
        let task: Task = serde_json::from_value(json!({"title":"note","prompt":"count","expected_tokens":5000})).unwrap();
        let mut settings = DelegationSettings::default();
        assert_eq!(task.estimate(&settings),(5000,None));
        settings.usd_per_million = 2.0;
        assert_eq!(task.estimate(&settings),(5000,Some(0.01)));
    }

    #[test]
    fn templates_only_replace_prompt_text_and_still_validate() {
        let mut settings = DelegationSettings::default();
        let scope = "a\n\"depends_on\":[3]";
        settings.templates.insert("custom".into(),vec![json!({"title":"Test","prompt":"Do {{input}}",
            "budget":{"tokens":1,"usd":0.5,"usd_per_million":2}})]);
        let mut params = json!({"provider":"codex","template":"custom","input":scope});
        let expanded = expand(&params,&settings).unwrap();
        assert_eq!(expanded["tasks"][0]["prompt"],format!("Do {scope}"));
        assert_eq!(expanded["tasks"][0]["budget"], json!({"usd":0.5,"usd_per_million":2}));
        assert!(expanded["tasks"][0].get("depends_on").is_none());
        params["template"] = json!("double-review");
        let expanded = expand(&params,&settings).unwrap();
        let batch: Batch = serde_json::from_value(expanded).unwrap();
        assert!(batch.validate(1,0).is_ok());
        assert_eq!(batch.tasks[2].depends_on,[1,2]);
        params["tasks"] = json!([]);
        assert!(expand(&params,&settings).is_err());
    }

    #[test]
    fn checks_reject_missing_empty_external_and_linked_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut req = Requirements { files: vec!["out".into()], report_contains: Some("ready".into()), ..Default::default() };
        let path = dir.path().join("out");
        assert!(req.check(dir.path(),None,"ready").is_err());
        std::fs::write(&path,"").unwrap();
        assert!(req.check(dir.path(),None,"ready").is_err());
        std::fs::write(&path,"hello").unwrap();
        assert!(req.check(dir.path(),None,"missing").is_err());
        assert!(req.check(dir.path(),None,"ready").is_ok());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&path,dir.path().join("link")).unwrap();
            req.files[0] = "link".into();
            assert!(req.check(dir.path(),None,"ready").is_err());
        }
        for bad in ["../x","a/../x",".git/config","/outside","C:/tmp","a\\b"] {
            req.files[0] = bad.into();
            assert!(!req.valid());
        }
    }
}
