//! The GitHub token, from `gh auth token`.
//!
//! Robi keeps no token of its own. `gh auth token --hostname <host>` runs on the
//! host, never in a sandbox; the answer is held in memory for the process and
//! read again once after a `401`. The token is never logged, stored, or put in
//! an event.

use std::collections::HashMap;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::agent::forge::Unavailable;
use crate::agent::sandbox::{run_command, Request};

const GH_TIMEOUT: Duration = Duration::from_secs(15);

pub struct GhTokens {
    cache: tokio::sync::Mutex<HashMap<String, String>>,
}

impl GhTokens {
    pub fn new() -> Self {
        Self {
            cache: Default::default(),
        }
    }

    /// The token for `host`, or why there is none.
    pub async fn token(&self, host: &str) -> Result<String, Unavailable> {
        let mut cache = self.cache.lock().await;
        if let Some(token) = cache.get(host) {
            return Ok(token.clone());
        }
        let token = read_token(host).await?;
        cache.insert(host.to_owned(), token.clone());
        Ok(token)
    }

    /// Drop the held token, so the next call asks `gh` again.
    pub async fn forget(&self, host: &str) {
        self.cache.lock().await.remove(host);
    }
}

impl Default for GhTokens {
    fn default() -> Self {
        Self::new()
    }
}

/// `gh` on the login shell's `PATH`, which is where a GUI app finds Homebrew.
fn gh_env() -> Vec<(String, String)> {
    let mut env = vec![
        ("PATH".to_owned(), crate::agent::mcp::login_path()),
        ("GH_PROMPT_DISABLED".to_owned(), "1".to_owned()),
        ("NO_COLOR".to_owned(), "1".to_owned()),
    ];
    for key in ["HOME", "USER", "XDG_CONFIG_HOME", "GH_CONFIG_DIR"] {
        if let Ok(value) = std::env::var(key) {
            env.push((key.to_owned(), value));
        }
    }
    env
}

async fn read_token(host: &str) -> Result<String, Unavailable> {
    let env = gh_env();
    let Some(gh) = crate::agent::mcp::resolve_command("gh", &env) else {
        return Err(Unavailable {
            reason: "the GitHub CLI (gh) is not installed".into(),
            fix: Some("brew install gh".into()),
        });
    };
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_owned());
    let output = run_command(Request {
        argv: vec![
            gh.to_string_lossy().into_owned(),
            "auth".into(),
            "token".into(),
            "--hostname".into(),
            host.to_owned(),
        ],
        cwd: home.into(),
        env,
        timeout: GH_TIMEOUT,
        output_limit: 64 * 1024,
        cancel: CancellationToken::new(),
        tap: Default::default(),
    })
    .await
    .map_err(|err| Unavailable {
        reason: format!("gh auth token did not run: {err}"),
        fix: None,
    })?;
    let token = output.stdout.trim();
    if output.exit_code != 0 || token.is_empty() {
        return Err(Unavailable {
            reason: format!("gh is not signed in to {host}"),
            fix: Some(format!("gh auth login --hostname {host}")),
        });
    }
    Ok(token.to_owned())
}
