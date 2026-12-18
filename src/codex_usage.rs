//! Read-only Codex quota requests. The provider CLI owns authentication.
//! Never send a prompt, open a thread or change the foreground account.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;
use tc_agent::sessions::ProfileUsageReport;
use tc_core::agent::AgentKind;
use tc_core::model::AgentProfile;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::app::{App, AppMsg};
use crate::{paths, platform, profiles};

pub struct Reading {
    generation: u64,
    id: String,
    home: PathBuf,
    email: Option<String>,
    limits: Option<ProfileUsageReport>,
}

impl App {
    pub(crate) fn poll_codex_usage(&mut self, accounts: &[AgentProfile], visible: bool, now: Instant) {
        if cfg!(test) { return; }
        let Some(path) = self.lsp.path_env.clone() else { return };
        let interval = Duration::from_secs(if visible { 30 } else { 60 });
        if self.codex_poll_at.is_some_and(|at| now.saturating_duration_since(at) < interval) {
            return;
        }
        let preset = self.preset_for_agent(AgentKind::Codex);
        let Ok((program, _)) = crate::model_catalog::direct_cli(AgentKind::Codex, &preset.command) else { return };
        // Scripted runs use the isolated fixture unless a live test explicitly
        // opts in. A fixture home must never reach the installed CLI.
        #[cfg(debug_assertions)]
        let fixture = std::env::var_os("TERNARYCODE_AGENT_HOME").map(PathBuf::from);
        #[cfg(debug_assertions)]
        if (fixture.is_some() || std::env::var_os("TERNARYCODE_DEV_SCRIPT").is_some()
            && std::env::var("TERNARYCODE_LIVE_CODEX_E2E").as_deref() != Ok("1"))
            && !fixture.as_ref().is_some_and(|root| root.join("quota-test/codex") == Path::new(&program))
        {
            self.codex_poll_at = Some(now);
            return;
        }
        let mut tasks = Vec::new();
        for p in accounts.iter().filter(|p| p.enabled && p.agent == AgentKind::Codex && p.api_key.as_deref().is_none_or(str::is_empty)) {
            let Some(rt) = self.profiles_rt.get(&p.id) else { continue };
            if rt.usage_updated.is_none() || rt.usage.signed_in == Some(false) || self.codex_polling.contains(&p.id) { continue; }
            let Ok(target) = self.model_target(preset.clone(), self.active, Some(&p.id)) else { continue };
            let home = target.config_roots().codex;
            if !home.is_absolute() { continue; }
            #[cfg(debug_assertions)]
            if fixture.as_ref().is_some_and(|root| !home.starts_with(root)) { continue; }
            self.codex_polling.insert(p.id.clone());
            tasks.push(Reading { generation: self.usage_scan_gen, id: p.id.clone(), home,
                email: rt.usage.account_email.clone(), limits: None });
        }
        self.codex_poll_at = Some(now);
        if tasks.is_empty() { return; }
        let (tx, ctx) = (self.app_tx.clone(), self.ctx.clone());
        self.rt.spawn(async move {
            let exe = tc_lsp::servers::resolve(&program, &path).filter(|p| p.is_absolute());
            let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
            for mut result in tasks {
                let Ok(slot) = permits.clone().acquire_owned().await else { return };
                let (tx, ctx, exe, path) = (tx.clone(), ctx.clone(), exe.clone(), path.clone());
                tokio::spawn(async move {
                    let _slot = slot;
                    if let Some(exe) = exe {
                        result.limits = tokio::time::timeout(Duration::from_secs(10),
                            query(&exe, &path, &result.home)).await.ok().flatten();
                    }
                    let _ = tx.send(AppMsg::CodexLimits(Box::new(result)));
                    ctx.request_repaint();
                });
            }
        });
    }

    pub(crate) fn receive_codex_usage(&mut self, result: Reading, now: Instant) {
        let Reading { generation, id, home, email, limits } = result;
        self.codex_polling.remove(&id);
        if generation != self.usage_scan_gen {
            self.codex_poll_at = None;
            return;
        }
        let preset = self.preset_for_agent(AgentKind::Codex);
        let Ok(target) = self.model_target(preset, self.active, Some(&id)) else { return };
        let Some(rt) = self.profiles_rt.get_mut(&id) else { return };
        if target.config_roots().codex != home || rt.usage.account_email != email || rt.usage.signed_in == Some(false) {
            return;
        }
        let Some(limits) = limits else {
            rt.quota_check_failed = true;
            self.push_companion_now();
            return;
        };
        rt.quota_check_failed = false;
        let mut report = rt.usage.clone();
        report.signed_in = Some(true);
        merge(&mut report, &limits);
        let changed = self.apply_profile_usage_report(&id, report, now);
        if changed.meta_changed { self.settings_changed(); }
        if changed.clear_limit { self.clear_profile_rate_limit(&id, now); }
        self.push_companion_now();
    }
}

/// A disk rescan supplies token totals. Only a newer quota reading can replace
/// the provider's windows, and never across a sign-out or identity change.
pub(crate) fn merge(report: &mut ProfileUsageReport, limits: &ProfileUsageReport) {
    if report.signed_in != Some(true) || limits.quota_fetched_at_unix.is_none()
        || report.quota_fetched_at_unix > limits.quota_fetched_at_unix { return; }
    for (dst, src) in [(&mut report.window_5h, &limits.window_5h), (&mut report.window_weekly, &limits.window_weekly)] {
        dst.used_percent = src.used_percent;
        dst.resets_at_unix = src.resets_at_unix;
        dst.window_minutes = src.window_minutes;
    }
    if limits.plan_type.is_some() { report.plan_type.clone_from(&limits.plan_type); }
    report.quota_fetched_at_unix = limits.quota_fetched_at_unix;
}

async fn query(exe: &Path, path: &std::ffi::OsStr, home: &Path) -> Option<ProfileUsageReport> {
    let mut cmd = platform::command(exe);
    cmd.args(["app-server", "--listen", "stdio://"]);
    read_command(cmd, path, home).await
}

async fn read_command(mut cmd: std::process::Command, path: &std::ffi::OsStr, home: &Path) -> Option<ProfileUsageReport> {
    cmd.current_dir(paths::home_dir()).env("PATH", path).env("CODEX_HOME", home)
        .env_remove("OPENAI_API_KEY").env_remove("CODEX_API_KEY")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = tokio::process::Command::from(cmd).kill_on_drop(true).spawn().ok()?;
    let mut input = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?.take(1024 * 1024)).lines();
    input.write_all(b"{\"id\":1,\"method\":\"initialize\",\"params\":{\"clientInfo\":{\"name\":\"ternarycode\",\"version\":\"1\"}}}\n").await.ok()?;
    while let Some(line) = lines.next_line().await.ok()? {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg.get("error").is_some() { return None; }
        match msg["id"].as_u64() {
            Some(1) => {
                input.write_all(b"{\"method\":\"initialized\",\"params\":{}}\n{\"id\":2,\"method\":\"account/rateLimits/read\",\"params\":{\"excludeResetCreditDetails\":true}}\n").await.ok()?;
            }
            Some(2) => {
                let report = parse(&msg["result"], profiles::now_unix_secs());
                drop(input);
                let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
                return report;
            }
            _ => {}
        }
    }
    None
}

fn parse(data: &Value, now: i64) -> Option<ProfileUsageReport> {
    let limits = data["rateLimitsByLimitId"].get("codex").unwrap_or(&data["rateLimits"]);
    let mut report = ProfileUsageReport {
        quota_fetched_at_unix: Some(now),
        plan_type: limits["planType"].as_str().map(str::to_owned),
        ..Default::default()
    };
    for name in ["primary", "secondary"] {
        let w = &limits[name];
        let Some(pct) = w["usedPercent"].as_f64().filter(|p| (0.0..=100.0).contains(p)) else { continue };
        let reset = w["resetsAt"].as_i64();
        if reset.is_some_and(|r| r <= now) { continue; }
        let minutes = w["windowDurationMins"].as_u64().and_then(|m| u32::try_from(m).ok());
        let dest = if minutes.map_or(name == "primary", |m| m <= 720) {
            &mut report.window_5h
        } else { &mut report.window_weekly };
        dest.used_percent = Some(pct as f32);
        dest.window_minutes = minutes;
        dest.resets_at_unix = reset;
    }
    (report.window_5h.used_percent.is_some() || report.window_weekly.used_percent.is_some()).then_some(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_provider_windows_without_mixing_local_tokens_or_older_reports() {
        let data = json!({"rateLimitsByLimitId":{"codex":{
            "planType":"team",
            "primary":{"usedPercent":12,"windowDurationMins":300,"resetsAt":5000},
            "secondary":{"usedPercent":2,"windowDurationMins":10080,"resetsAt":6000}
        }},"rateLimits":{"primary":{"usedPercent":88}}});
        let limits = parse(&data, 100).unwrap();
        let mut report = ProfileUsageReport::default();
        report.window_5h.tokens.input = 123;
        report.window_weekly.turns = 4;
        report.signed_in = Some(false);
        merge(&mut report, &limits);
        assert_eq!(report.window_5h.used_percent, None);
        report.signed_in = Some(true);
        merge(&mut report, &limits);
        assert_eq!(report.window_5h.used_percent, Some(12.0));
        assert_eq!(report.window_weekly.used_percent, Some(2.0));
        assert_eq!(report.window_5h.tokens.input, 123);
        assert_eq!(report.window_weekly.turns, 4);
        assert_eq!(report.plan_type.as_deref(), Some("team"));
        let free = json!({"rateLimits":{"primary":{"usedPercent":24,"windowDurationMins":43200}}});
        merge(&mut report, &parse(&free, 99).unwrap());
        assert_eq!(report.window_weekly.used_percent, Some(2.0));
        merge(&mut report, &parse(&free, 101).unwrap());
        assert_eq!(report.window_5h.used_percent, None);
        assert_eq!(report.window_weekly.window_minutes, Some(43200));
        assert_eq!(report.window_weekly.used_percent, Some(24.0));
    }

    #[test]
    fn never_invents_zero_or_presents_failed_or_old_readings_as_live() {
        for data in [json!(null), json!({"rateLimits":{"primary":{"usedPercent":101}}}),
            json!({"rateLimits":{"primary":{"usedPercent":100,"resetsAt":99}}})] {
            assert!(parse(&data, 100).is_none());
        }
        let mut rt = profiles::ProfileRuntime {
            usage: parse(&json!({"rateLimits":{"primary":{"usedPercent":0}}}), 100).unwrap(),
            ..Default::default()
        };
        assert!(rt.fresh_quota(100));
        assert!(!rt.fresh_quota(99));
        assert!(!rt.fresh_quota(191));
        rt.quota_check_failed = true;
        assert!(!rt.fresh_quota(101));
        rt.quota_check_failed = false;
        rt.usage.quota_fetched_at_unix = None;
        assert!(!rt.fresh_quota(101));
    }

    // Run this test executable as a stand-in app-server on all three platforms.
    #[test]
    fn quota_stub() {
        use std::io::{BufRead, Write};
        if std::env::var_os("TC_QUOTA_TEST_CHILD").is_none() { return; }
        let mut lines = std::io::stdin().lock().lines();
        let mut recv = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
        assert_eq!(recv()["method"], "initialize");
        println!("{}", json!({"id":1,"result":{}}));
        std::io::stdout().flush().unwrap();
        assert_eq!(recv()["method"], "initialized");
        let req = recv();
        assert_eq!(req["method"], "account/rateLimits/read");
        assert_eq!(req["params"]["excludeResetCreditDetails"], true);
        assert!(std::env::var_os("OPENAI_API_KEY").is_none());
        assert!(std::env::var_os("CODEX_API_KEY").is_none());
        let home = PathBuf::from(std::env::var_os("CODEX_HOME").unwrap());
        let id: i32 = home.file_name().unwrap().to_str().unwrap().parse().unwrap();
        if id == 3 {
            println!("{}", json!({"id":2,"error":{"code":-1}}));
        } else {
            println!("{}", json!({"id":2,"result":{"rateLimits":{"primary":{"usedPercent":id*10}}}}));
        }
    }

    #[tokio::test]
    async fn five_isolated_homes_do_not_share_results_or_failures() {
        let mut children = vec![];
        for id in 1..=5 {
            children.push(tokio::spawn(async move {
                let mut cmd = platform::command(std::env::current_exe().unwrap());
                cmd.args(["--exact", "codex_usage::tests::quota_stub", "--nocapture", "--quiet"])
                    .env("TC_QUOTA_TEST_CHILD", "1").env("OPENAI_API_KEY", "ignore").env("CODEX_API_KEY", "ignore");
                let home = std::env::temp_dir().join(id.to_string());
                let path = std::env::var_os("PATH").unwrap();
                let reading = tokio::time::timeout(Duration::from_secs(10), read_command(cmd, &path, &home)).await.unwrap();
                assert_eq!(reading.and_then(|r| r.window_5h.used_percent), (id != 3).then_some((id * 10) as f32));
            }));
        }
        for child in children { child.await.unwrap(); }
    }
}
