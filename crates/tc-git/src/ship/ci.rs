//! Read-only forge APIs. All endpoints and links are built from the selected
//! remote and numeric IDs. Never execute a command or open a URL from a job.
use super::*;

#[derive(Debug, Clone)]
pub struct Run {
    pub id: u64,
    pub title: String,
    pub number: u64,
    pub author: String,
    pub workflow: String,
    pub branch: String,
    pub sha: String,
    pub event: String,
    pub status: String,
    pub created: String,
    pub attempt: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub stage: String,
    pub allow_failure: bool,
    pub status: String,
    pub started: String,
    pub ended: String,
    pub steps: Vec<(String, String)>,
    pub url: String,
}

#[derive(Debug, Default)]
pub struct Jobs {
    pub rows: Vec<Job>,
    pub truncated: bool,
}

pub fn active(status: &str) -> bool {
    matches!(status, "running" | "in_progress" | "queued" | "waiting" | "pending" | "requested"
        | "created" | "preparing" | "waiting_for_resource" | "canceling")
}

fn field(v: &JsonVal, name: &str) -> String {
    v.str_field(name).unwrap_or_default().chars().filter(|c| !c.is_control()).take(320).collect()
}

fn state(v: &JsonVal) -> String {
    field(v, if v.str_field("conclusion").is_some() { "conclusion" } else { "status" })
}

fn request(cli: &Path, root: &Path, web: &Web, path: Option<&OsStr>, suffix: &str) -> Result<JsonVal,GhError> {
    let repo = &web.repo;
    if (web.forge == Forge::GitHub && !is_safe_repo_slug(repo)) || repo.split('/').any(|part|
        part.is_empty() || matches!(part, "." | "..") ||
            !part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_'|b'.')))
    {
        return Err(GhError::Failed("Invalid project path.".into()));
    }
    let (mut cmd, endpoint) = match web.forge {
        Forge::GitHub => (gh(cli, root, path), format!("repos/{repo}/actions/runs{suffix}")),
        Forge::GitLab => (glab(cli, root, web, path), format!("projects/{}/pipelines{suffix}", repo.replace('/', "%2F"))),
    };
    cmd.args(["api", "--hostname", &web.host, &endpoint]);
    let output = output_of(&mut cmd, None, Some(Duration::from_secs(15)))
        .map_err(|msg| history_error(cli, root, web, path, msg))?;
    parse_json(&output).ok_or_else(invalid)
}

fn invalid() -> GhError { GhError::Failed("Unexpected CI response.".into()) }

fn rows<'a>(v: &'a JsonVal, web: &Web, key: &str) -> Result<&'a [JsonVal], GhError> {
    match web.forge {
        Forge::GitHub => v.arr_field(key).ok_or_else(invalid),
        Forge::GitLab => if let JsonVal::Arr(list) = v { Ok(list) } else { Err(invalid()) },
    }
}

pub fn runs(cli: &Path, root: &Path, web: &Web, path: Option<&OsStr>) -> Result<Vec<Run>, GhError> {
    let v = request(cli, root, web, path, "?per_page=30")?;
    let mut rows = parse_runs(&v, web)?;
    if web.forge == Forge::GitLab { add_commit_titles(root, &mut rows); }
    Ok(rows)
}

// GitLab's pipeline list doesn't include commit subjects. Resolve known objects
// in one local, read-only invocation. Missing commits keep the forge title.
fn add_commit_titles(root: &Path, rows: &mut [Run]) {
    let ids: Vec<_> = rows.iter().map(|r| &r.sha).filter(|s|
        matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())).collect();
    if ids.is_empty() { return; }
    let mut cmd = git(root);
    cmd.env("GIT_NO_LAZY_FETCH", "1").args(["log", "--no-walk", "--ignore-missing", "-z",
        "--format=%H%x09%an%x09%s"]).args(ids).arg("--");
    let Ok(out) = output_of(&mut cmd,None,Some(Duration::from_secs(3))) else { return };
    for record in out.split('\0') {
        let mut parts = record.splitn(3, '\t');
        let (Some(sha), Some(author), Some(title)) = (parts.next(), parts.next(), parts.next()) else { continue };
        for row in rows.iter_mut().filter(|r| r.sha == sha) {
            row.author = author.chars().filter(|c| !c.is_control()).take(80).collect();
            if !title.trim().is_empty() { row.title = title.chars().filter(|c| !c.is_control()).take(320).collect(); }
        }
    }
}

fn parse_runs(v: &JsonVal, web: &Web) -> Result<Vec<Run>, GhError> {
    let github = web.forge == Forge::GitHub;
    rows(v, web, "workflow_runs")?.iter().map(|item| {
        let id = item.u64_field("id").ok_or_else(invalid)?;
        let branch = field(item, if github { "head_branch" } else { "ref" });
        let workflow = field(item, "name");
        let mut title = field(item, "display_title");
        if title.is_empty() { title = if workflow.is_empty() { branch.clone() } else { workflow.clone() }; }
        let route = if github { "actions/runs" } else { "-/pipelines" };
        let number = item.u64_field(if github { "run_number" } else { "iid" }).unwrap_or(id);
        let author = item.field("actor").map(|a| field(a, "login")).unwrap_or_default();
        Ok(Run { id, number, author, title, branch, workflow, status: state(item), attempt: item.u64_field("run_attempt"),
            sha: field(item, if github { "head_sha" } else { "sha" }),
            event: field(item, if github { "event" } else { "source" }),
            created: field(item, "created_at"), url: format!("{}/{route}/{id}", web.url()) })
    }).collect()
}

pub fn jobs(cli: &Path, root: &Path, web: &Web, run: u64, path: Option<&OsStr>) -> Result<Jobs, GhError> {
    let mut result = Jobs::default();
    for page in 1..=5 {
        let v = request(cli, root, web, path, &format!("/{run}/jobs?per_page=100&page={page}"))?;
        let page_rows = rows(&v,web,"jobs")?;
        for item in page_rows {
            let job = parse_job(item,web,run)?;
            if !result.rows.iter().any(|j| j.id == job.id) { result.rows.push(job); }
        }
        if page_rows.len() < 100 || v.u64_field("total_count").is_some_and(|n| result.rows.len() as u64 >= n) {
            return Ok(result);
        }
    }
    result.truncated = true;
    Ok(result)
}

fn parse_job(v: &JsonVal, web: &Web, run: u64) -> Result<Job,GhError> {
    let github = web.forge == Forge::GitHub;
    let id = v.u64_field("id").ok_or_else(invalid)?;
    let url = if github { format!("{}/actions/runs/{run}/job/{id}", web.url()) }
        else { format!("{}/-/jobs/{id}", web.url()) };
    let steps = v.arr_field("steps").unwrap_or_default().iter()
        .map(|s| (field(s,"name"),state(s))).collect();
    Ok(Job { id, allow_failure: v.bool_field("allow_failure") == Some(true), name: field(v,"name"), stage: field(v,"stage"), status: state(v),
        started: field(v,"started_at"), ended: field(v,if github { "completed_at" } else { "finished_at" }),
        steps, url })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_conclusion_overrides_completed_and_only_remote_links_are_used() {
        let web = parse_remote_url("https://github.com/sample/test.git").unwrap();
        let v = parse_json(r#"{"workflow_runs":[{"id":17,"name":"CI","display_title":"Merge fix","head_branch":"main","status":"completed","conclusion":"failure","html_url":"https://invalid.test"}]}"#).unwrap();
        let run = parse_runs(&v,&web).unwrap().remove(0);
        assert_eq!(run.status,"failure");
        assert_eq!(run.url,"https://github.com/sample/test/actions/runs/17");
        let job = parse_job(&parse_json(r#"{"id":42,"steps":[{"name":"Test","status":"completed","conclusion":"failure"}],"status":"in_progress"}"#).unwrap(),&web,17).unwrap();
        assert!(active(&job.status));
        assert_eq!(job.steps[0].1,"failure");
        assert!(parse_runs(&parse_json("{}").unwrap(),&web).is_err());
    }

    #[test]
    fn gitlab_commit_subjects_are_local_and_missing_objects_do_not_hide_other_runs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        run(git(root).args(["init", "-b", "main"])).unwrap();
        run(git(root).args(["-c", "user.name=Dana", "-c", "user.email=d@example.com", "-c", "commit.gpgsign=false",
            "commit", "--allow-empty", "-m", "Fix mobile layout"])).unwrap();
        let head = crate::rev_parse(root, "HEAD").unwrap();
        let web = parse_remote_url("git@gitlab.com:team/sub/project.git").unwrap();
        let mut rows = parse_runs(&parse_json(r#"[{"id":10,"ref":"main"},{"id":11,"ref":"dev"}]"#).unwrap(), &web).unwrap();
        rows[0].sha = head;
        rows[1].sha = "a".repeat(40);
        add_commit_titles(root, &mut rows);
        assert_eq!(rows[0].title, "Fix mobile layout");
        assert_eq!(rows[0].author, "Dana");
        assert_eq!(rows[1].title, "dev");
    }

    #[test]
    fn nested_gitlab_groups_use_pipeline_ids_and_stage_names() {
        let web = parse_remote_url("git@gitlab.com:team/sub/project.git").unwrap();
        let run = parse_runs(&parse_json(r#"[{"id":123,"iid":9,"ref":"dev","status":"pending"}]"#).unwrap(),&web).unwrap().remove(0);
        assert_eq!(run.number,9);
        assert!(active(&run.status));
        assert!(run.url.ends_with("/team/sub/project/-/pipelines/123"));
        let job = parse_job(&parse_json(r#"{"id":54,"stage":"build","status":"failed"}"#).unwrap(),&web,123).unwrap();
        assert_eq!(job.stage,"build");
        assert!(job.url.ends_with("/-/jobs/54"));
        assert!(!active(&job.status));
    }
}
