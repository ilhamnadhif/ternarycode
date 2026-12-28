//! Only an account's explicit native-chat API key can name a secret. Never
//! expand ambient environment values, project variables or tool arguments.
use std::process::Stdio;
use std::time::Duration;
use tc_chat::ChatAgentConfig;
use tc_core::agent::AgentKind;
use crate::i18n::t;

const SERVICE: &str = "TernaryCode.NativeAPI";
const LOCAL: &str = "keyring://";
const OP: &str = "op://";

pub fn key_name(agent: AgentKind) -> Option<&'static str> {
    match agent {
        AgentKind::Claude => Some("ANTHROPIC_API_KEY"),
        AgentKind::Codex => Some("OPENAI_API_KEY"),
        _ => None,
    }
}

pub fn protected(value: &str) -> bool {
    value.starts_with(LOCAL) || value.starts_with(OP)
}

fn account(reference: &str) -> Option<&str> {
    reference.strip_prefix(LOCAL).filter(|s| s.len() == 29
        && s.bytes().enumerate().all(|(i, b)| if i % 5 == 4 { b == b'-' } else { b.is_ascii_alphanumeric() }))
}

fn validate(reference: &str) -> Result<(), String> {
    if account(reference).is_some() { return Ok(()); }
    if let Some(path) = reference.strip_prefix(OP)
        && path.len() <= 1024 && !path.chars().any(char::is_control)
        && (3..=4).contains(&path.split('/').count())
        && path.split('/').all(|part| !part.trim().is_empty())
    {
        return Ok(());
    }
    Err(t("Use a 1Password reference like op://vault/item/field or enter a new API key.").into())
}

fn valid_key(key: &str) -> bool {
    !key.trim().is_empty() && key.len() <= 1800 && !key.chars().any(char::is_control)
}

pub fn store(value: &str) -> Result<String, String> {
    let value = value.trim();
    if protected(value) {
        validate(value)?;
        return Ok(value.into());
    }
    // Stay below the OS credential size limits, including security -i's
    // hex-encoded stdin limit on macOS. Never fall back to an argv secret.
    if !valid_key(value) { return Err(t("Enter a single-line API key up to 1800 bytes.").into()); }
    let id = crate::companion::random_token(24);
    crate::agy_vault::default_store().write(SERVICE, &id, value.as_bytes())
        .map_err(|_| t("Could not save to the system keyring. Unlock it and try again.").to_string())?;
    Ok(format!("{LOCAL}{id}"))
}

pub fn remove(value: &str) -> Result<(), String> {
    if let Some(id) = account(value) {
        crate::agy_vault::default_store().delete(SERVICE, id)
            .map_err(|_| t("Remove the unused TernaryCode.NativeAPI entry from the system keyring.").to_string())?;
    }
    Ok(())
}

async fn read(reference: String) -> Result<String, String> {
    validate(&reference)?;
    let failed = t("Could not read the API key. Unlock your vault and check the account reference.");
    let bytes = if let Some(id) = account(&reference) {
        let id = id.to_owned();
        tokio::task::spawn_blocking(move || crate::agy_vault::default_store().read(SERVICE, &id))
            .await.ok().and_then(Result::ok).flatten().ok_or(failed)?
    } else {
        let op = tokio::task::spawn_blocking(|| {
            tc_chat::transport::resolve_executable("op", Some(&tc_chat::merge_user_path(None)))
        }).await.map_err(|_| failed)?;
        if !op.is_absolute() || !op.is_file() || (cfg!(windows) && !op.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))) {
            return Err(t("Install the 1Password CLI (op) and sign in before opening this account.").into());
        }
        let mut command = tokio::process::Command::new(op);
        command.args(["read", "--no-newline", &reference]).current_dir(crate::paths::home_dir())
            .kill_on_drop(true).stdin(Stdio::null()).stderr(Stdio::null());
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let output = tokio::time::timeout(Duration::from_secs(45), command.output())
            .await.map_err(|_| failed)?.map_err(|_| failed)?;
        if !output.status.success() { return Err(failed.into()); }
        output.stdout
    };
    let value = String::from_utf8(bytes).map_err(|_| failed)?;
    if !valid_key(&value) { return Err(failed.into()); }
    Ok(value)
}

pub async fn prepare(mut cfg: ChatAgentConfig, reference: Option<String>) -> Result<ChatAgentConfig, String> {
    if let Some(reference) = reference {
        let key = key_name(cfg.agent).ok_or(t("This provider does not support native key references."))?;
        if cfg.env.get(key).is_none_or(|s| !s.is_empty()) {
            return Err(t("Remove the duplicate API key from Extra environment.").into());
        }
        cfg.env.insert(key.into(), read(reference).await?);
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_account_scoped_secret_references() {
        assert!(validate("op://Private/My account/API key").is_ok());
        assert!(validate("op://Private/Login/section/token").is_ok());
        for bad in ["op://a/b", "op://a//c", "op://a/b/c\nd", "keyring://../test", "--help"] {
            assert!(validate(bad).is_err());
        }
        assert!(account(&format!("keyring://{}", crate::companion::random_token(24))).is_some());
        assert!(!valid_key(&"x".repeat(1801)));
        assert!(!valid_key("a\0b"));
    }

    #[test]
    #[ignore = "writes and removes a unique temporary key in the real OS credential store"]
    fn native_vault_roundtrip() {
        let secret = crate::companion::random_token(48);
        let reference = store(&secret).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let actual = rt.block_on(read(reference.clone()));
        remove(&reference).unwrap();
        assert!(actual.is_ok_and(|s| s == secret));
        assert!(rt.block_on(read(reference)).is_err());
    }
}
