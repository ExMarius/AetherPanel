//! Minimal Tailcat transport used by the community prototype.
//!
//! This module starts the host-side `tailcat serve` process and reads its
//! output. The matching Fabric client prototype lives in `client/`.

use std::{process::Stdio, time::Instant};

use anyhow::{Context, Result};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
};

/// A running Tailcat server and the invitation address, once it is known.
pub struct Session {
    pub child: Child,
    pub address: Option<String>,
    pub started_at: Instant,
}

/// Start `tailcat serve --key=new <port>` and return the child plus its output lines.
///
/// A fresh key makes each invitation single-session instead of reusing a saved Tailcat key.
///
/// The caller owns the returned `Session` and must keep it alive while players
/// use the invitation. Set `AETHER_TAILCAT` to use a non-PATH executable.
pub async fn start(port: u16) -> Result<(Session, mpsc::UnboundedReceiver<String>)> {
    let binary = std::env::var("AETHER_TAILCAT").unwrap_or_else(|_| "tailcat".to_string());
    let mut command = Command::new(&binary);
    command
        .arg("serve")
        .arg("--key=new")
        .arg(port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn().with_context(|| {
        format!("cannot start Tailcat '{binary}'; install it or set AETHER_TAILCAT to its path")
    })?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = mpsc::unbounded_channel();

    if let Some(stdout) = stdout {
        spawn_reader(stdout, tx.clone());
    }
    if let Some(stderr) = stderr {
        spawn_reader(stderr, tx);
    }

    Ok((
        Session {
            child,
            address: None,
            started_at: Instant::now(),
        },
        rx,
    ))
}

fn spawn_reader<R>(reader: R, tx: mpsc::UnboundedSender<String>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

/// Extract a Tailcat address from a human-readable status line.
///
/// Tailcat prints addresses after phrases such as `listening with new
/// address:`. Both short `tc...` addresses and longer self-contained addresses
/// start with `tc`.
pub fn extract_address(line: &str) -> Option<String> {
    line.split_whitespace()
        .map(|token| {
            token.trim_matches(|ch: char| {
                matches!(
                    ch,
                    '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' | '.' | '"' | '\''
                )
            })
        })
        .find(|token| {
            token.starts_with("tc")
                && token.len() >= 12
                && token
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '='))
        })
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::extract_address;

    #[test]
    fn extracts_tailcat_address_from_status_line() {
        let line = "# Server listening with new address: tcABCDEFGHIJKLMNOP";
        assert_eq!(
            extract_address(line),
            Some("tcABCDEFGHIJKLMNOP".to_string())
        );
    }

    #[test]
    fn extracts_documented_tailcat_address_format() {
        let address = "tcomFwWCCcjS5nKNqAod034nWoJZW0LZqDhhC8U_dKdnDRYQ8uNGFpGQEu";
        let line = format!("# Server listening with new address: {address}");
        assert_eq!(extract_address(&line), Some(address.to_string()));
    }

    #[test]
    fn ignores_unrelated_output() {
        assert_eq!(extract_address("tailcat serve 25565"), None);
        assert_eq!(extract_address("starting server"), None);
    }
}
