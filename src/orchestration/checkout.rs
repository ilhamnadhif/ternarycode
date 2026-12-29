//! Prepare a whole batch off the UI thread. The project list is updated only
//! after rechecking both the originating session and its discovery snapshot.
use super::*;
use std::path::PathBuf;
use tc_core::model::{ProjectSave, WorktreeSave};
use tc_git::worktree as git;

#[derive(Clone, Copy, Default, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum Isolation {
    #[default]
    Auto,
    Worktree,
    Shared,
}

impl Task {
    fn placement(&self, batch: Isolation) -> Isolation {
        match self.isolation.unwrap_or(batch) {
            Isolation::Auto if self.verify.changes => Isolation::Worktree,
            Isolation::Auto if self.sandbox == Sandbox::ReadOnly => Isolation::Shared,
            mode => mode,
        }
    }
}

impl Batch {
    fn placements(&self) -> Vec<Isolation> {
        self.tasks.iter().map(|task| task.placement(self.isolation)).collect()
    }
}

struct Tree {
    name: String,
    path: PathBuf,
    branch: String,
    cwd: PathBuf,
}

#[derive(Default)]
pub(super) struct Checkouts {
    repo: PathBuf,
    base: String,
    start: String,
    // Task indices must survive interleaved shared and isolated sessions.
    plans: Vec<Isolation>,
    trees: BTreeMap<usize, Tree>,
    preview: bool,
    pub(super) non_git: bool,
}

impl Drop for Checkouts {
    fn drop(&mut self) {
        if self.trees.is_empty() { return; }
        // A cancelled launch must never force-remove an edited checkout or ref.
        let trees = std::mem::take(&mut self.trees);
        let (repo, start) = (self.repo.clone(), self.start.clone());
        std::thread::spawn(move || {
            for tree in trees.into_values() {
                if git::head(&tree.path).as_ref() == Some(&start)
                    && git::current_branch(&tree.path).as_ref() == Some(&tree.branch)
                    && git::remove(&repo, &tree.path, false).is_ok()
                {
                    let _ = git::delete_branch(&repo, &tree.branch, false);
                }
            }
        });
    }
}

pub(super) struct Pending {
    pub(super) call: CallMsg,
    generation: u64,
    reply: Reply,
    target: Target,
    catalog: Catalog,
    cwd: PathBuf,
    project: u64,
    result: tokio::sync::oneshot::Receiver<Result<Checkouts, String>>,
}

impl App {
    pub(super) fn prepare_trees(&mut self, call: CallMsg, generation: u64, reply: Reply, target: Target, catalog: Catalog) {
        let pane = &self.panes[&call.pane];
        let (cwd, project) = (pane.cwd.clone(), pane.project);
        let Some(root) = self.root_project(project) else { return send(reply, Err("Project closed.".into())) };
        let source = self.project(project).unwrap().path.clone();
        let path = root.path.clone();
        let batch = match self.worker_batch(call.pane, &call.args) {
            Ok((b,_)) => b,
            Err(e) => return send(reply, Err(e)),
        };
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let placements = batch.placements();
        let mut plans = Vec::new();
        for (i, task) in batch.tasks.iter().enumerate() {
            if placements[i] == Isolation::Shared { continue; }
            let slug: String = task.title.split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|s| !s.is_empty()).take(4).collect::<Vec<_>>().join("-").to_ascii_lowercase().chars().take(32).collect();
            let name = format!("{}-{:04x}", if slug.is_empty() { "agent" } else { &slug }, (nonce as u16).wrapping_add(i as u16));
            plans.push((i, Tree { branch: self.worktree_branch(&name), path: self.worktree_dir(root, &name), name, cwd: PathBuf::new() }));
        }
        let (tx, result) = tokio::sync::oneshot::channel();
        let ctx = self.ctx.clone();
        let dir = cwd.clone();
        self.rt.spawn_blocking(move || {
            let result = (|| {
                let mut ready = Checkouts::default();
                ready.plans = placements;
                ready.preview = batch.preview;
                let repo = tc_git::repo_root(&source);
                ready.non_git = repo.is_none() && [&source, &dir].iter().all(|path|
                    path.ancestors().all(|p| p.join(".git").symlink_metadata().is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)));
                if plans.is_empty() { return Ok(ready); }
                let Some(repo) = repo else {
                    if !ready.plans.contains(&Isolation::Worktree) && ready.non_git {
                        return Ok(ready);
                    }
                    return Err("Worktree unavailable. Use a Git repository with a commit or remove the worktree requirement. Never initialize or commit without user approval.".into());
                };
                if crate::paths::canonical(&tc_git::git_path(&path, "objects")?) != crate::paths::canonical(&tc_git::git_path(&repo, "objects")?)
                    || tc_git::repo_root(&dir).as_ref() != Some(&repo)
                {
                    return Err("Select the repository root before delegating to isolated worktrees.".into());
                }
                let relative = dir.strip_prefix(&repo).map_err(|_| "Working directory outside the repository.")?;
                ready.base = git::current_branch(&repo).ok_or("Check out a local branch before delegating.")?;
                ready.start = git::head(&repo).ok_or("Commit the initial project before creating worker worktrees.")?;
                ready.repo = repo;
                if batch.preview { return Ok(ready); }
                for (index, mut tree) in plans {
                    if tx.is_closed() { return Err("Cancelled.".into()); }
                    if tree.path.exists() { return Err("Worktree path already exists.".into()); }
                    git::add(&ready.repo, &tree.path, &tree.branch, &ready.start)?;
                    tree.cwd = tree.path.join(relative);
                    let ok = tree.cwd.is_dir() && crate::paths::canonical(&tree.cwd).starts_with(crate::paths::canonical(&tree.path));
                    ready.trees.insert(index, tree);
                    if !ok { return Err("The current folder is absent from the committed checkout.".into()); }
                }
                Ok(ready)
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        self.team.checkouts.push(Pending { call, generation, reply, target, catalog, project, cwd, result });
    }

    pub(super) fn finish_trees(&mut self, ctx: &egui::Context) {
        for mut job in std::mem::take(&mut self.team.checkouts) {
            if job.reply.is_closed() { continue; }
            let result = match job.result.try_recv() {
                Ok(result) => result,
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                    self.team.checkouts.push(job);
                    continue;
                }
                Err(_) => Err("Worktree preparation interrupted.".into()),
            };
            let result = result.and_then(|mut trees| {
                let pane = self.active_team_client(job.call.pane, &job.call.token)
                    .filter(|p| p.generation == job.generation && p.cwd == job.cwd && p.project == job.project)
                    .ok_or("Parent session changed.")?;
                let target = self.worker_target(job.target.provider_id(), pane.project, job.call.args["profile"].as_str())?;
                if target != job.target { return Err("Launch settings changed.".into()); }
                self.spawn_workers(ctx, &job.call, &job.catalog, target, Some(&mut trees))
            });
            send(job.reply, result);
        }
    }
}

impl Checkouts {
    pub(super) fn validate(&self, batch: &Batch) -> Result<(), String> {
        if self.preview != batch.preview || self.plans != batch.placements()
            || (!self.preview && (0..self.plans.len()).any(|i| self.isolated(i) != self.trees.contains_key(&i)))
        {
            return Err("Workspace requirements changed. Preview the assignments again.".into());
        }
        Ok(())
    }

    fn isolated(&self, index: usize) -> bool {
        match self.plans[index] {
            Isolation::Shared => false,
            Isolation::Worktree => true,
            Isolation::Auto => !self.start.is_empty(),
        }
    }

    pub(super) fn describe(&self, index: usize, task: &Task) -> Value {
        let (mode, reason) = if self.isolated(index) {
            ("worktree", if self.plans[index] == Isolation::Worktree { "required" } else { "write_capable" })
        } else if self.non_git {
            ("shared", "no_git")
        } else if task.sandbox == Sandbox::ReadOnly {
            ("shared", "read_only")
        } else {
            ("shared", "explicit")
        };
        json!({"isolation":mode,"reason":reason,"sandbox":task.sandbox,
            "base":self.isolated(index).then_some(&self.base),"start":self.isolated(index).then_some(&self.start)})
    }

    pub(super) fn mount(&mut self, index: usize, app: &mut App, ctx: &egui::Context, project: u64) -> Option<(u64, PathBuf)> {
        let tree = self.trees.remove(&index)?;
        let id = app.new_id();
        let root = app.root_project(project).unwrap();
        let parent = root.id;
        let child = Project::from_save(&ProjectSave {
            id, name: tree.name, path: crate::paths::canonical(&tree.path), parent: Some(parent), color: root.color,
            worktree: Some(WorktreeSave { branch: tree.branch, base: self.base.clone(), start: self.start.clone() }),
            ..Default::default()
        });
        app.watch_project(ctx, &child);
        app.projects.push(child);
        app.project_mut(parent).unwrap().folded = false;
        app.refresh_git(id);
        Some((id, crate::paths::canonical(&tree.cwd)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Isolation::*;

    fn resolve(input: Value, parent: Option<&str>) -> Result<Batch, String> {
        let mut batch: Batch = serde_json::from_value(input).unwrap();
        let link = batch.validate(1, 0)?;
        for task in &mut batch.tasks { task.resolve_sandbox(link.provider, parent)?; }
        Ok(batch)
    }

    #[test]
    fn mixed_intents_choose_per_task_without_granting_permissions() {
        let batch = resolve(json!({"provider":"codex","tasks":[
            {"title":"A","prompt":"Audit local changes. Do not edit files."},
            {"title":"B","prompt":"Tolong periksa layout dan perbaiki navigasi."},
            {"title":"C","prompt":"Cek tautan, jangan ubah file."},
            {"title":"D","prompt":"Review and fix bugs","route":"review"},
            {"title":"E","prompt":"Compare reports","route":"research"},
            {"title":"F","prompt":"Audit and run checks","sandbox":"workspace"},
            {"title":"G"}
        ]}), None).unwrap();
        assert_eq!(batch.placements(), [Shared,Auto,Shared,Auto,Shared,Auto,Auto]);
        assert_eq!(batch.tasks[0].sandbox, Sandbox::ReadOnly);
        assert_eq!(batch.tasks[1].sandbox, Sandbox::Inherit);
        let other = resolve(json!({"provider":"claude","tasks":[{"title":"A","prompt":"Audit changes"}]}), None).unwrap();
        assert_eq!(other.placements(), [Auto]);
        let limited = resolve(json!({"provider":"codex","tasks":[
            {"title":"A","prompt":"Edit files","sandbox":"workspace"}
        ]}), Some("plan")).unwrap();
        assert_eq!(limited.tasks[0].sandbox, Sandbox::ReadOnly);
        assert_eq!(limited.placements(), [Shared]);
    }

    #[test]
    fn overrides_and_verification_are_checked_before_mounting() {
        let batch = resolve(json!({"provider":"codex","isolation":"shared","tasks":[
            {"title":"A","prompt":"Review files","isolation":"worktree"},
            {"title":"B","prompt":"Write files","isolation":"auto"},
            {"title":"C","prompt":"Write files"},
            {"title":"D","prompt":"Write files","isolation":"auto","verify":{"changes":true}}
        ]}), None).unwrap();
        assert_eq!(batch.placements(), [Worktree,Auto,Shared,Worktree]);
        assert_eq!(batch.tasks[0].sandbox, Sandbox::ReadOnly);
        for settings in [json!({"isolation":"shared"}),json!({"sandbox":"read_only"})] {
            let mut task = json!({"title":"A","prompt":"Write","verify":{"changes":true}});
            task.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
            assert!(resolve(json!({"provider":"codex","tasks":[task]}), None).is_err());
        }
    }
}
