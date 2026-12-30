//! On-demand, read-only views for paired clients. The desktop chooses the
//! repository, CLI, host and remote. No shell strings or paths on the wire.
use super::*;
use crate::i18n::t;
use serde_json::{Value, json};
use std::path::Path;
use tc_git::{history, ship::{self, ci, GhError}};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    pane: PaneId,
    view: View,
}
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum View { Changes, Commits, Requests, Issues, Runs, Jobs(u64) }

pub(super) async fn dispatch(state: &Arc<ServerState>, body: &[u8]) -> DispatchResponse {
    static READS: Semaphore = Semaphore::const_new(2);
    let response = |status, value: Value| DispatchResponse {
        status, content_type: "application/json", body: value.to_string(),
    };
    let unavailable = || response(400, json!({"error":t("Repository unavailable.")}));
    let Ok(query) = serde_json::from_slice::<Query>(body) else { return unavailable() };
    let (root, secrets) = {
        let published = state.history.read();
        let Some(root) = published.roots.get(&query.pane) else { return unavailable() };
        (root.clone(), published.secrets.clone())
    };
    let Ok(permit) = READS.try_acquire() else {
        return response(429, json!({"error":t("Busy. Try again shortly.")}));
    };
    let folder = root.clone();
    let work = tokio::task::spawn_blocking(move || {
        let _guard = permit;
        read(&folder, query.view, &secrets)
    });
    let Ok(Ok(result)) = tokio::time::timeout(Duration::from_secs(18), work).await else {
        return unavailable();
    };
    if state.history.read().roots.get(&query.pane) != Some(&root) { return unavailable(); }
    match result {
        Ok(data) => response(200, data),
        Err(msg) => response(400, json!({"error": t(msg)})),
    }
}

fn forge_error(error: GhError) -> &'static str {
    match error {
        GhError::SignedOut(_) => "Sign in to the Git provider on desktop.",
        GhError::Failed(_) => "Could not read the repository. Check access on desktop.",
    }
}

fn read(root: &Path, view: View, secrets: &[String]) -> Result<Value, &'static str> {
    const UNAVAILABLE: &str = "Repository unavailable.";
    // A project opened at a subdirectory must not grant access to a parent repo.
    let repo = tc_git::repo_root(root).ok_or(UNAVAILABLE)?;
    if repo.canonicalize().map_err(|_| UNAVAILABLE)? != root.canonicalize().map_err(|_| UNAVAILABLE)? {
        return Err(UNAVAILABLE);
    }
    let clean = |s: &str| native::clipped(s, 320, secrets);
    match view {
        View::Changes => {
            let paths = history::changed_paths(root, 201).map_err(|_| UNAVAILABLE)?;
            let entries: Vec<_> = paths.iter().take(200).map(|(state, path)| json!({
                "status":state, "title":clean(path)
            })).collect();
            return Ok(json!({"rows":entries, "more":paths.len()>200}));
        }
        View::Commits => {
            let page = history::log(root, 40, 0, None, None).map_err(|_| UNAVAILABLE)?;
            let entries: Vec<_> = page.commits.iter().map(|c| json!({
                "title":clean(&c.subject), "sha":c.short, "author":clean(&c.author),
                "time":c.time, "body":native::clipped(&c.body, 1024, secrets)
            })).collect();
            return Ok(json!({"rows":entries,"more":page.has_more}));
        }
        _ => {}
    }
    let web = ship::facts(root).remote.and_then(|r| r.web).ok_or("No supported remote.")?;
    static PATH: std::sync::LazyLock<std::ffi::OsString> = std::sync::LazyLock::new(tc_lsp::servers::user_path);
    let cli = tc_lsp::servers::resolve(web.forge.cli_name(), &PATH).ok_or("Install the Git provider CLI on desktop.")?;
    let path = Some(PATH.as_os_str());
    let mut more = false;
    let entries: Vec<Value> = match view {
        View::Requests => ship::list_requests(&cli, root, &web, 30, path).map_err(forge_error)?
            .iter().take(30).map(|p| json!({"title":clean(&p.title), "number":p.number,
                "branch":clean(&p.branch), "author":clean(&p.author), "status":format!("{:?}",p.state),
                "checks":format!("{:?}",p.checks)})).collect(),
        View::Issues => ship::list_issues(&cli, root, &web, 30, path).map_err(forge_error)?
            .iter().take(30).map(|i| json!({"title":clean(&i.title), "number":i.number,
                "author":clean(&i.author), "labels":clean(&i.labels.join(", "))})).collect(),
        View::Runs => ci::runs(&cli, root, &web, path).map_err(forge_error)?
            .iter().take(30).map(|r| json!({"id":r.id, "number":r.number, "title":clean(&r.title),
                "status":clean(&r.status), "sha":clean(&r.sha), "author":clean(&r.author),
                "branch":clean(&r.branch), "created":clean(&r.created)})).collect(),
        View::Jobs(id) if id > 0 => {
            let jobs = ci::jobs(&cli, root, &web, id, path).map_err(forge_error)?;
            more = jobs.truncated || jobs.rows.len() > 100;
            jobs.rows.iter().take(100).map(|j| json!({"title":clean(&j.name),"stage":clean(&j.stage),
                "status":clean(&j.status),"started":clean(&j.started),"ended":clean(&j.ended),
                "steps":j.steps.iter().take(20).map(|(name,state)| (native::clipped(name,100,secrets),
                    native::clipped(state,32,secrets))).collect::<Vec<_>>()})).collect()
        }
        _ => return Err(UNAVAILABLE),
    };
    Ok(json!({"rows":entries,"forge":web.forge.label(),"more":more}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_accept_only_known_views_and_numeric_job_ids() {
        for view in [json!("changes"), json!("runs"), json!({"jobs":42})] {
            assert!(serde_json::from_value::<Query>(json!({"pane":3,"view":view})).is_ok());
        }
        for invalid in [json!({"pane":3,"view":"commits","path":".."}), json!({"pane":3,"view":"push"}),
            json!({"pane":3,"view":{"jobs":"other"}})] {
            assert!(serde_json::from_value::<Query>(invalid).is_err());
        }
    }

    #[test]
    fn local_changes_stay_in_the_published_root_and_redact_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(std::process::Command::new("git").args(["init","-q"]).current_dir(root).status().unwrap().success());
        std::fs::create_dir(root.join("sub")).unwrap();
        let secret = "a-private-project-identifier";
        std::fs::write(root.join(secret), "hidden content").unwrap();
        let data = read(root,View::Changes,&[secret.into()]).unwrap();
        assert_eq!(data["rows"][0]["status"], "??");
        assert!(!data.to_string().contains(secret));
        assert!(read(&root.join("sub"),View::Changes,&[]).is_err());
    }
}
