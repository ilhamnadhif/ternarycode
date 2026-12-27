//! Worktrees for agent runs: one repository, a folder and a branch per agent, so agents working
//! in the same repository never write over each other's files. Everything goes through the git
//! command line, like the rest of this crate; nothing here touches the user's index or the
//! main folder's checkout.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use super::{check_rev, git, parse_oid, rev_parse, run, trim_line};

/// A commit on a branch: its short id and its subject line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub short: String,
    pub subject: String,
    /// Who made it (its author's name) and when (Unix seconds).
    pub author: String,
    pub time: i64,
}

/// Creates `dir` as a new worktree of the repository at `repo`, on a new branch `branch` that
/// starts at `base`. Returns the commit it starts from.
pub fn add(repo: &Path, dir: &Path, branch: &str, base: &str) -> Result<String, String> {
    check_rev(base)?;
    check_branch(branch)?;
    run(git(repo).args(["worktree", "add", "-b", branch, "--"]).arg(dir).arg(base)).map_err(reason)?;
    let out = run(git(dir).args(["rev-parse", "HEAD"])).map_err(reason)?;
    parse_oid(&out)
}

/// Removes the worktree at `dir` (its folder too). `force` removes it with changes not
/// committed in it (they are lost). A folder already gone is only forgotten by git.
pub fn remove(repo: &Path, dir: &Path, force: bool) -> Result<(), String> {
    if !dir.exists() {
        return run(git(repo).args(["worktree", "prune"])).map(|_| ()).map_err(reason);
    }
    let mut cmd = git(repo);
    cmd.args(["worktree", "remove"]);
    if force {
        cmd.arg("--force");
    }
    run(cmd.arg("--").arg(dir)).map(|_| ()).map_err(reason)
}

/// Deletes a branch: only when it is merged into its upstream or HEAD, unless `force`.
pub fn delete_branch(repo: &Path, branch: &str, force: bool) -> Result<(), String> {
    check_branch(branch)?;
    run(git(repo).args(["branch", if force { "-D" } else { "-d" }, branch])).map(|_| ()).map_err(reason)
}

/// The local branches, by name.
pub fn branches(repo: &Path) -> Vec<String> {
    let Ok(out) = run(git(repo).args(["for-each-ref", "--format=%(refname:short)", "refs/heads/"])) else {
        return Vec::new();
    };
    let mut names: Vec<String> = String::from_utf8_lossy(&out).lines().map(str::to_string).filter(|l| !l.is_empty()).collect();
    names.sort();
    names
}

/// The commit checked out in `dir` (`None` without commits).
pub fn head(dir: &Path) -> Option<String> {
    rev_parse(dir, "HEAD^{commit}")
}

/// The branch checked out in `dir` (`None` when detached or without commits).
pub fn current_branch(dir: &Path) -> Option<String> {
    let out = run(git(dir).args(["symbolic-ref", "--short", "-q", "HEAD"])).ok()?;
    let name = String::from_utf8_lossy(trim_line(&out)).into_owned();
    (!name.is_empty()).then_some(name)
}

/// The short id and the commit time (Unix seconds) of `rev`.
pub fn commit_line(repo: &Path, rev: &str) -> Option<(String, i64)> {
    check_rev(rev).ok()?;
    let out = run(git(repo).args(["log", "-1", "--format=%h%x00%ct", rev, "--"])).ok()?;
    let line = String::from_utf8_lossy(trim_line(&out)).into_owned();
    let (short, time) = line.split_once('\0')?;
    Some((short.to_string(), time.trim().parse().ok()?))
}

/// How many commits `head` has that `base` has not (ahead), and the other way (behind).
pub fn ahead_behind(repo: &Path, base: &str, head: &str) -> Result<(usize, usize), String> {
    check_rev(base)?;
    check_rev(head)?;
    let out = run(git(repo).args(["rev-list", "--left-right", "--count", &format!("{base}...{head}"), "--"]))?;
    let text = String::from_utf8_lossy(trim_line(&out)).into_owned();
    let mut it = text.split_whitespace().map(|n| n.parse::<usize>().unwrap_or(0));
    let behind = it.next().unwrap_or(0);
    let ahead = it.next().unwrap_or(0);
    Ok((ahead, behind))
}

/// How many files the commits of `head` changed since it left `base`.
pub fn files_changed(repo: &Path, base: &str, head: &str) -> Result<usize, String> {
    check_rev(base)?;
    check_rev(head)?;
    let out = run(git(repo).args(["diff", "--no-ext-diff", "--no-relative", "--name-only", "-z", &format!("{base}...{head}"), "--"]))?;
    Ok(out.split(|b| *b == 0).filter(|r| !r.is_empty()).count())
}

/// What the commits of `head` changed since it left `base`: files, lines added, lines removed.
pub fn diff_stat(repo: &Path, base: &str, head: &str) -> Result<(usize, u32, u32), String> {
    check_rev(base)?;
    check_rev(head)?;
    let out = run(git(repo).args(["diff", "--no-ext-diff", "--no-relative", "--numstat", "-z", &format!("{base}...{head}"), "--"]))?;
    let text = String::from_utf8_lossy(&out);
    let (mut files, mut adds, mut dels) = (0, 0, 0);
    // "<added>\t<removed>\t<path>\0" (a rename: "<added>\t<removed>\t\0<old>\0<new>\0").
    let mut fields = text.split('\0');
    while let Some(rec) = fields.next() {
        let mut it = rec.splitn(3, '\t');
        let (Some(a), Some(d), Some(path)) = (it.next(), it.next(), it.next()) else { continue };
        if path.is_empty() {
            fields.next();
            fields.next();
        }
        files += 1;
        adds += a.parse::<u32>().unwrap_or(0);
        dels += d.parse::<u32>().unwrap_or(0);
    }
    Ok((files, adds, dels))
}

/// Whether commit `a` is in the history of `b` (merged into it).
pub fn is_ancestor(repo: &Path, a: &str, b: &str) -> bool {
    check_rev(a).is_ok() && check_rev(b).is_ok() && run(git(repo).args(["merge-base", "--is-ancestor", a, b])).is_ok()
}

/// The commit `a` and `b` both come from.
pub fn merge_base(repo: &Path, a: &str, b: &str) -> Result<String, String> {
    check_rev(a)?;
    check_rev(b)?;
    let out = run(git(repo).args(["merge-base", a, b]))?;
    parse_oid(&out)
}

/// The tree of a commit.
pub fn tree_of(repo: &Path, commit: &str) -> Result<String, String> {
    check_rev(commit)?;
    rev_parse(repo, &format!("{commit}^{{tree}}")).ok_or_else(|| format!("could not read the tree of {commit}"))
}

/// The commits in `to` that are not in `from`, newest first (at most 100).
pub fn commits(repo: &Path, from: &str, to: &str) -> Result<Vec<Commit>, String> {
    check_rev(from)?;
    check_rev(to)?;
    let out = run(git(repo).args(["log", "--max-count=100", "--format=%h%x00%an%x00%ct%x00%s", &format!("{from}..{to}"), "--"]))?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(4, '\0');
            let short = it.next()?.to_string();
            let author = it.next()?.to_string();
            let time = it.next()?.trim().parse().unwrap_or(0);
            let subject = it.next()?.to_string();
            Some(Commit { short, subject, author, time })
        })
        .collect())
}

/// For each file changed by the commits in `to` that are not in `from`: the newest of them
/// that changed it (its short id), by path from the repository root.
pub fn last_commit_by_file(repo: &Path, from: &str, to: &str) -> Result<HashMap<String, String>, String> {
    check_rev(from)?;
    check_rev(to)?;
    let out = run(git(repo).args(["log", "--max-count=500", "--format=%x01%h", "--name-only", "--no-renames", "-z", &format!("{from}..{to}"), "--"]))?;
    let mut by_file = HashMap::new();
    let mut current = String::new();
    let mut after_header = false;
    for raw in out.split(|b| *b == 0) {
        let rec = String::from_utf8_lossy(raw);
        if let Some(short) = rec.strip_prefix('\u{1}')
            && !short.is_empty()
            && short.bytes().all(|b| b.is_ascii_hexdigit())
        {
            current = short.to_string();
            after_header = true;
        } else if !current.is_empty() {
            let path = if after_header {
                after_header = false;
                rec.strip_prefix('\n').unwrap_or(&rec)
            } else {
                &rec
            };
            if !path.is_empty() {
                by_file.entry(path.to_string()).or_insert_with(|| current.clone());
            }
        }
    }
    Ok(by_file)
}

/// The files not committed in `dir` (changed, added, deleted, new; each file of a new folder),
/// by path from its top, sorted.
pub fn dirty_files(dir: &Path) -> Result<Vec<String>, String> {
    let out = run(git(dir).args(["status", "--porcelain=v1", "-z", "--untracked-files=all"])).map_err(reason)?;
    let mut files = Vec::new();
    let mut records = out.split(|b| *b == 0);
    while let Some(rec) = records.next() {
        if rec.len() < 4 {
            continue;
        }
        if matches!(rec[0], b'R' | b'C') || matches!(rec[1], b'R' | b'C') {
            // The old name of a rename follows as a record of its own (also for one in the
            // working tree, ` R new\0old`).
            records.next();
        }
        files.push(String::from_utf8_lossy(&rec[3..]).into_owned());
    }
    files.sort();
    Ok(files)
}

/// Preview committed changes with Git's three-way merge engine without
/// touching either working tree or index. Status 1 means a real conflict.
pub fn merge_conflicts(repo: &Path, a: &str, b: &str, destination: Option<&Path>) -> Result<Vec<String>, String> {
    check_rev(a)?;
    check_rev(b)?;
    let output = git(repo).args(["merge-tree", "--write-tree", "--name-only", "-z", a, b])
        .output().map_err(|e| e.to_string())?;
    if output.status.success() {
        if let Some(target) = destination {
            let tree = parse_oid(output.stdout.split(|&b| b == 0).next().unwrap_or_default())?;
            protect_local_files(target, a, &tree)?;
        }
        return Ok(Vec::new());
    }
    if output.status.code() != Some(1) {
        return Err(reason(String::from_utf8_lossy(&output.stderr).into_owned()));
    }
    let mut fields = output.stdout.split(|&b| b == 0);
    parse_oid(fields.next().unwrap_or_default())?;
    let files: Vec<_> = fields.take_while(|s| !s.is_empty()).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    if files.is_empty() { return Err("Git reported an unresolved merge.".into()); }
    Ok(files)
}

/// A non-fast-forward merge can overwrite ignored files even with
/// --no-overwrite-ignore. Inspect additions in the actual merge result, including
/// rename destinations. Never follow links when checking parent directories.
fn protect_local_files(target: &Path, base: &str, result: &str) -> Result<(), String> {
    let additions = run(git(target).args([
        "diff-tree", "-r", "--no-commit-id", "--no-renames", "--diff-filter=A",
        "--name-only", "-z", base, result, "--",
    ]))?;
    if additions.is_empty() { return Ok(()); }
    let root = super::repo_root(target).ok_or("Missing merge destination.")?;
    for raw in additions.split(|&b| b == 0).filter(|s| !s.is_empty()) {
        let relative = super::path_from_bytes(raw);
        let mut parts = relative.components().peekable();
        let mut path = root.clone();
        while let Some(part) = parts.next() {
            let std::path::Component::Normal(name) = part else { return Err("Invalid merge path.".into()) };
            path.push(name);
            match path.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(format!("{}: {e}", path.display())),
                Ok(meta) if parts.peek().is_some() && meta.is_dir() && !meta.is_symlink() => {}
                Ok(_) => return Err(format!("Move this local path before merging: {}", path.display())),
            }
        }
    }
    Ok(())
}

/// Include both endpoints of renames. Touching the same path is advisory,
/// since edits in different hunks may still merge cleanly.
pub fn touched(dir: &Path, base: &str) -> Result<HashSet<String>, String> {
    let fork = merge_base(dir, base, "HEAD")?;
    let out = run(git(dir).args(["diff", "--no-renames", "--name-only", "-z", &fork, "HEAD", "--"]))?;
    let mut paths: HashSet<_> = out.split(|&b| b == 0).filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned()).collect();
    paths.extend(dirty_files(dir)?);
    Ok(paths)
}

/// What git ignores at the top of the repository (files and folders, by name; folders end in
/// `/`), at most 40: what a new worktree does not get unless it is copied.
pub fn ignored_top(repo: &Path) -> Vec<String> {
    let Ok(out) = run(git(repo).args(["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"])) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut names = Vec::new();
    for rec in out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let path = String::from_utf8_lossy(rec);
        // `git ls-files --directory` collapses fully-ignored directories to `dir/`; a path with
        // a non-empty suffix after `/` is a nested ignored file inside a tracked directory and
        // must NOT be reported as a top-level ignored folder.
        let top = match path.split_once('/') {
            Some((first, "")) => format!("{first}/"),
            Some(_) => continue,
            None => path.into_owned(),
        };
        if seen.insert(top.clone()) {
            names.push(top);
        }
        if names.len() >= 40 {
            break;
        }
    }
    names.sort();
    names
}

/// Stages every change (added, modified, deleted, renamed) in `dir` and commits it with `message`.
/// Runs non-interactively with timeouts so hooks cannot hang the caller. Returns the new commit's
/// short id, or git's/hook's output on failure.
pub fn commit_all(dir: &Path, message: &str) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("Write a commit message first.".to_string());
    }
    let mut add = git(dir);
    add.env("GIT_TERMINAL_PROMPT", "0").args(["add", "-A"]);
    super::ship::output_of(&mut add, None, Some(std::time::Duration::from_secs(60)))?;
    let mut commit = git(dir);
    commit
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["commit", "--cleanup=whitespace", "-F", "-"]);
    super::ship::output_of(&mut commit, Some(message.as_bytes()), Some(std::time::Duration::from_secs(120)))?;
    let out = run(git(dir).args(["rev-parse", "--short", "HEAD"])).map_err(reason)?;
    Ok(String::from_utf8_lossy(trim_line(&out)).into_owned())
}

/// Rejects branch names git would read as an option or would not take.
fn check_branch(name: &str) -> Result<(), String> {
    if valid_branch(name) { Ok(()) } else { Err(format!("invalid branch name {name:?}")) }
}

/// A branch name git accepts (`git check-ref-format --branch`), kept simple: letters, digits,
/// `-`, `_`, `.` and `/` between parts, no `..`, no part starting with `.` or `-`, no `.lock`.
pub fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && !name.contains("..")
        && !name.ends_with('/')
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && !part.starts_with('-')
                && !part.ends_with(".lock")
                && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        })
}

/// Git's own words for why a command failed (without the command line and `fatal:`), for the
/// message the user reads.
fn reason(error: String) -> String {
    // `run` says "`git …` failed in <dir>: <stderr>".
    let detail = match error.find(" failed in ") {
        Some(i) => error[i..].split_once(": ").map_or(error.as_str(), |(_, d)| d),
        None => error.as_str(),
    };
    let first = detail.lines().find(|l| l.starts_with("fatal:") || l.starts_with("error:")).unwrap_or(detail);
    first.trim_start_matches("fatal:").trim_start_matches("error:").trim().to_string()
}

/// The two commit IDs are pinned before testing. Updating the base is a
/// fast-forward to that exact merge commit, never a second merge calculation.
pub struct Candidate {
    base: String,
    head: String,
    commit: String,
}

impl Candidate {
    pub fn prepare(repo: &Path, path: &Path, base_branch: &str, branch: &str, checkout: &Path) -> Result<Self,String> {
        let base = head(repo).ok_or("Missing target commit")?;
        let tip = head(path).ok_or("Missing source commit")?;
        let mut candidate = Self { base, head: tip, commit: String::new() };
        candidate.validate(repo,path,base_branch,branch)?;
        if is_ancestor(repo,&candidate.head,&candidate.base) { return Err("Already integrated.".into()); }
        let tree = parse_oid(&run(git(repo).args(["merge-tree","--write-tree",&candidate.base,&candidate.head]))?)?;
        protect_local_files(repo, &candidate.base, &tree)?;
        let message = format!("Merge {branch} into {base_branch} after verification");
        candidate.commit = parse_oid(&run(git(repo).args(["commit-tree",&tree,"-p",&candidate.base,"-p",&candidate.head,"-m",&message]))?)?;
        run(git(repo).args(["worktree","add","--detach","--"]).arg(checkout).arg(&candidate.commit))?;
        Ok(candidate)
    }

    fn validate(&self, repo: &Path, path: &Path, base_branch: &str, branch: &str) -> Result<(),String> {
        for (dir,expected,oid) in [(repo,base_branch,&self.base), (path,branch,&self.head)] {
            if current_branch(dir).as_deref() != Some(expected) || head(dir).as_ref() != Some(oid)
                || !dirty_files(dir)?.is_empty() {
                return Err(format!("Check that {expected} is still checked out, clean and unchanged."));
            }
            for marker in ["MERGE_HEAD","REBASE_HEAD","rebase-merge","rebase-apply","CHERRY_PICK_HEAD","REVERT_HEAD"] {
                if super::git_path(dir,marker)?.exists() { return Err("Finish the active Git operation first.".into()); }
            }
        }
        Ok(())
    }

    pub fn integrate(&self, repo: &Path, path: &Path, base_branch: &str, branch: &str, checkout: &Path) -> Result<(),String> {
        if head(checkout).as_ref() != Some(&self.commit)
            || !git(checkout).args(["diff","--quiet","HEAD","--"]).status().is_ok_and(|s| s.success()) {
            return Err("The test changed tracked files or the merge commit.".into());
        }
        self.validate(repo,path,base_branch,branch)?;
        protect_local_files(repo, &self.base, &self.commit)?;
        run(git(repo).args(["merge","--ff-only","--no-overwrite-ignore",&self.commit]))?;
        if head(repo).as_ref() != Some(&self.commit) { return Err("Target moved while merging. Inspect Git history.".into()); }
        Ok(())
    }

    pub fn source(&self) -> &str { &self.head }
}

/// Cleanup is deliberately stricter than Git's normal worktree removal, which
/// may remove ignored local files such as build artifacts or credentials.
pub fn remove_integrated(repo: &Path, path: &Path, branch: &str, expected: &str) -> Result<(),String> {
    if !path.join(".git").is_file() || current_branch(path).as_deref() != Some(branch)
        || head(path).as_deref() != Some(expected) || !is_ancestor(repo,expected,"HEAD")
        || !run(git(path).args(["status","--porcelain=v1","--untracked-files=all","--ignored","--ignore-submodules=none"]))?.is_empty()
        || !run(git(path).args(["ls-files","--others","--directory","-z"]))?.is_empty()
    { return Err("The worktree has changed or contains local files.".into()); }
    run(git(repo).args(["worktree","remove","--"]).arg(path)).map(|_| ()).map_err(reason)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incoming_files_must_not_replace_ignored_local_data() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let worker = temp.path().join("worker");
        let test = temp.path().join("candidate");
        std::fs::create_dir(&repo).unwrap();
        run(git(&repo).args(["init", "-q", "-b", "main"])).unwrap();
        for (k, v) in [("user.name", "Test"), ("user.email", "test@example.org"), ("commit.gpgsign", "false")] {
            run(git(&repo).args(["config", k, v])).unwrap();
        }
        std::fs::write(repo.join(".gitignore"), "secrets/\n").unwrap();
        commit_all(&repo, "Base").unwrap();
        add(&repo, &worker, "tc/agent", "main").unwrap();
        std::fs::create_dir(worker.join("secrets")).unwrap();
        std::fs::write(worker.join("secrets/local.env"), "agent").unwrap();
        run(git(&worker).args(["add", "-f", "secrets/local.env"])).unwrap();
        run(git(&worker).args(["commit", "-qm", "Incoming file"])).unwrap();
        let check = || merge_conflicts(&worker, "main", "HEAD", Some(&repo));
        std::fs::create_dir(repo.join("secrets")).unwrap();
        std::fs::write(repo.join("secrets/unrelated"), "ok").unwrap();
        assert!(check().unwrap().is_empty());
        let local = repo.join("secrets/local.env");
        std::fs::write(&local, "original").unwrap();
        assert!(dirty_files(&repo).unwrap().is_empty());
        assert!(check().unwrap_err().contains("local.env"));
        assert!(Candidate::prepare(&repo, &worker, "main", "tc/agent", &test).is_err());
        std::fs::remove_file(&local).unwrap();
        let candidate = Candidate::prepare(&repo, &worker, "main", "tc/agent", &test).unwrap();
        std::fs::write(&local, "during tests").unwrap();
        assert!(candidate.integrate(&repo, &worker, "main", "tc/agent", &test).is_err());
        assert_eq!(std::fs::read_to_string(&local).unwrap(), "during tests");
    }

    #[test]
    fn only_integrate_a_stable_candidate_and_never_remove_ignored_files() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        let worker = root.path().join("worker");
        let test = root.path().join("test");
        std::fs::create_dir(&repo).unwrap();
        run(git(&repo).args(["init","-q","-b","main"])).unwrap();
        for (k,v) in [("user.name","Tester"),("user.email","tester@example.com"),("commit.gpgsign","false")] {
            run(git(&repo).args(["config",k,v])).unwrap();
        }
        std::fs::write(repo.join(".gitignore"),"local.env\n").unwrap();
        commit_all(&repo,"Start").unwrap();
        add(&repo,&worker,"tc/worker","main").unwrap();
        std::fs::write(worker.join("file"),"result").unwrap();
        commit_all(&worker,"Change").unwrap();
        let candidate = Candidate::prepare(&repo,&worker,"main","tc/worker",&test).unwrap();
        std::fs::write(repo.join("untracked"),"hold").unwrap();
        assert!(candidate.integrate(&repo,&worker,"main","tc/worker",&test).is_err());
        assert!(!repo.join("file").exists());
        std::fs::remove_file(repo.join("untracked")).unwrap();
        std::fs::write(test.join("file"),"changed during test").unwrap();
        assert!(candidate.integrate(&repo,&worker,"main","tc/worker",&test).is_err());
        std::fs::write(test.join("file"),"result").unwrap();
        candidate.integrate(&repo,&worker,"main","tc/worker",&test).unwrap();
        assert_eq!(head(&repo),head(&test));
        std::fs::write(worker.join("local.env"),"keep").unwrap();
        assert!(remove_integrated(&repo,&worker,"tc/worker",candidate.source()).is_err());
        assert!(worker.join("local.env").exists());
        std::fs::remove_file(worker.join("local.env")).unwrap();
        remove_integrated(&repo,&worker,"tc/worker",candidate.source()).unwrap();
        assert!(!worker.exists());
        assert!(branches(&repo).iter().any(|b| b == "tc/worker"));
    }

    #[test]
    fn branch_names() {
        for ok in ["tc/generics", "claude-2", "fix_lexer", "a/b/c", "v1.2"] {
            assert!(valid_branch(ok), "{ok}");
        }
        for bad in ["", "-x", "tc/", "a..b", ".hidden", "a/.b", "x.lock", "a.lock/b", "has space", "tc//x", "ünï"] {
            assert!(!valid_branch(bad), "{bad}");
        }
    }

    #[test]
    fn reasons_are_gits_own_words() {
        let e = "`git worktree add -b tc/x /tmp/x main` failed in /r: fatal: a branch named 'tc/x' already exists".to_string();
        assert_eq!(reason(e), "a branch named 'tc/x' already exists");
        assert_eq!(reason("could not run git: not found".into()), "could not run git: not found");
    }

    #[test]
    fn commit_all_stages_and_commits_all_changes() {
        let tmp = std::env::temp_dir().join(format!("tc-wt-commit-all-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let _ = run(git(&tmp).args(["init", "-q", "-b", "main"])).unwrap();
        let _ = run(git(&tmp).args(["config", "user.name", "Tester"])).unwrap();
        let _ = run(git(&tmp).args(["config", "user.email", "t@example.com"])).unwrap();
        std::fs::write(tmp.join("a.txt"), "v1\n").unwrap();
        std::fs::write(tmp.join("old.txt"), "bye\n").unwrap();
        let _ = run(git(&tmp).args(["add", "-A"])).unwrap();
        let _ = run(git(&tmp).args(["commit", "-qm", "init"])).unwrap();

        // Empty message rejected without committing.
        assert!(commit_all(&tmp, "   ").is_err());

        // Mix of untracked, modified, and deleted files.
        std::fs::write(tmp.join("a.txt"), "v2\n").unwrap();
        std::fs::write(tmp.join("readme2.md"), "# New\n").unwrap();
        std::fs::remove_file(tmp.join("old.txt")).unwrap();
        assert!(dirty_files(&tmp.join("missing-subdirectory")).is_err());
        assert_eq!(dirty_files(&tmp).unwrap().len(), 3);

        let short = commit_all(&tmp, "Update readme 2").expect("commit_all succeeds");
        assert!(!short.is_empty());
        assert!(dirty_files(&tmp).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ignored_top_excludes_tracked_dirs_with_nested_ignored_files() {
        let tmp = std::env::temp_dir().join(format!("tc-wt-ignored-top-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(tmp.join("docs")).unwrap();
        std::fs::create_dir_all(tmp.join("build")).unwrap();
        let _ = run(git(&tmp).args(["init", "-q", "-b", "main"])).unwrap();
        let _ = run(git(&tmp).args(["config", "user.name", "Tester"])).unwrap();
        let _ = run(git(&tmp).args(["config", "user.email", "t@example.com"])).unwrap();
        std::fs::write(tmp.join(".gitignore"), ".env\nbuild/\ndocs/*.tmp\n").unwrap();
        std::fs::write(tmp.join("docs/guide.md"), "tracked\n").unwrap();
        let _ = run(git(&tmp).args(["add", "-A"])).unwrap();
        let _ = run(git(&tmp).args(["commit", "-qm", "init"])).unwrap();

        std::fs::write(tmp.join(".env"), "SECRET=1\n").unwrap();
        std::fs::write(tmp.join("build/out.o"), "bin\n").unwrap();
        std::fs::write(tmp.join("docs/draft.tmp"), "ignored nested\n").unwrap();

        let top = ignored_top(&tmp);
        assert_eq!(top, vec![".env".to_string(), "build/".to_string()]);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
