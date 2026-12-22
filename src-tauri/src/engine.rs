//! Chat engine: drives the installed `claude` CLI, one process per turn.
//! The CLI owns auth (subscription login or API key), the agent loop and session history.

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;

/// One persona: its own CLI config dir (login, sessions, settings) and how it pays.
#[derive(Clone)]
pub struct Profile {
    pub config_dir: PathBuf,
    /// Some: bill this API key. None: use the subscription login stored for `config_dir`.
    pub api_key: Option<String>,
}

pub enum Session {
    New(String),
    Resume(String),
    /// One-shot call that leaves no session behind (title generation).
    Ephemeral,
}

/// Inherited from the launching shell, any of these would outrank the profile's own login.
const AUTH_ENV: [&str; 7] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "ANTHROPIC_PROFILE",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

fn claude_bin() -> PathBuf {
    if let Some(bin) = std::env::var_os("CLAUDE_BIN") {
        return bin.into();
    }
    // Apps launched from Finder get a bare PATH, so try the native installer's location first.
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".local/bin/claude"))
        .filter(|bin| bin.exists())
        .unwrap_or_else(|| "claude".into())
}

fn command(profile: &Profile) -> Result<Command> {
    std::fs::create_dir_all(&profile.config_dir)?;
    let mut cmd = Command::new(claude_bin());
    for var in AUTH_ENV {
        cmd.env_remove(var);
    }
    cmd.env("CLAUDE_CONFIG_DIR", &profile.config_dir)
        // Sessions are stored per working directory, so it has to stay the same across turns.
        .current_dir(&profile.config_dir);
    if let Some(key) = &profile.api_key {
        cmd.env("ANTHROPIC_API_KEY", key);
    }
    Ok(cmd)
}

fn start_error(e: std::io::Error) -> AppError {
    AppError {
        message: format!("Could not start the claude CLI: {e}"),
    }
}

/// The CLI's `auth status --json` for the profile. It exits 1 when logged out, with the JSON.
pub async fn auth_status(profile: &Profile) -> Result<serde_json::Value> {
    let output = command(profile)?
        .args(["auth", "status", "--json"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(start_error)?;
    Ok(serde_json::from_slice(&output.stdout)?)
}

/// Subscription login in the browser. Resolves once the CLI has stored the login.
// ponytail: no terminal, so if the browser cannot reach the CLI's local callback and the CLI
// asks for a pasted code, this waits out the timeout. Add a pty if that ever happens.
pub async fn login(profile: &Profile) -> Result<()> {
    let child = command(profile)?
        .args(["auth", "login", "--claudeai"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(start_error)?;
    let output = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
        .await
        .map_err(|_| AppError {
            message: "Login timed out after 5 minutes".to_string(),
        })??;
    if output.status.success() {
        Ok(())
    } else {
        Err(AppError {
            message: format!("Login failed: {}", String::from_utf8_lossy(&output.stderr).trim()),
        })
    }
}

pub async fn logout(profile: &Profile) -> Result<()> {
    command(profile)?
        .args(["auth", "logout"])
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(start_error)?;
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Event {
    Delta(String),
    Done,
    Failed(String),
}

/// One line of the CLI's `--output-format stream-json` output.
fn parse_line(line: &str) -> Option<Event> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    match v["type"].as_str()? {
        "stream_event" if v["event"]["type"] == "content_block_delta" => v["event"]["delta"]
            ["text"]
            .as_str()
            .map(|text| Event::Delta(text.to_string())),
        "result" if v["is_error"] == true => Some(Event::Failed(
            v["result"]
                .as_str()
                .or_else(|| v["errors"][0].as_str())
                .unwrap_or("unknown error")
                .to_string(),
        )),
        "result" => Some(Event::Done),
        _ => None,
    }
}

/// Run one turn and return the assistant's text. `on_delta` gets each text chunk as it streams.
// ponytail: text only. Tool use, thinking and permission prompts are Phase 3, hence `--tools ""`.
pub async fn run(
    profile: &Profile,
    session: &Session,
    model: &str,
    system_prompt: Option<&str>,
    content: &MessageContent,
    mut on_delta: impl FnMut(&str),
) -> Result<String> {
    let mut cmd = command(profile)?;
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json"])
        .args(["--verbose", "--include-partial-messages", "--tools", ""])
        .args(["--model", model]);
    match session {
        Session::New(id) => cmd.args(["--session-id", id]),
        Session::Resume(id) => cmd.args(["--resume", id]),
        Session::Ephemeral => cmd.arg("--no-session-persistence"),
    };
    if let Some(prompt) = system_prompt {
        cmd.args(["--system-prompt", prompt]);
    }

    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(start_error)?;

    let input = serde_json::json!({
        "type": "user",
        "message": { "role": "user", "content": content },
    });
    let mut stdin = child.stdin.take().expect("stdin is piped");
    stdin.write_all(format!("{input}\n").as_bytes()).await?;
    drop(stdin); // EOF ends the turn

    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let mut text = String::new();
    let mut outcome = None;
    while let Some(line) = lines.next_line().await? {
        match parse_line(&line) {
            Some(Event::Delta(delta)) => {
                on_delta(&delta);
                text.push_str(&delta);
            }
            Some(end) => outcome = Some(end),
            None => {}
        }
    }

    let output = child.wait_with_output().await?;
    match outcome {
        Some(Event::Done) => Ok(text),
        Some(Event::Failed(message)) => Err(AppError { message }),
        _ => Err(AppError {
            message: format!(
                "claude exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        }),
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ContentBlock {
    Text { text: String },
    Image { source: Base64Source },
    Document { source: Base64Source },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Base64Source {
    #[serde(rename = "type")]
    source_type: String,
    media_type: String,
    data: String,
}

/// Parse a stored attachment list (`[{data, media_type, ..}]`). Malformed JSON yields nothing.
fn sources(json: Option<&str>) -> Vec<Base64Source> {
    let items: Vec<serde_json::Value> = json
        .and_then(|j| serde_json::from_str(j).ok())
        .unwrap_or_default();
    items
        .iter()
        .filter_map(|item| {
            Some(Base64Source {
                source_type: "base64".to_string(),
                media_type: item.get("media_type")?.as_str()?.to_string(),
                data: item.get("data")?.as_str()?.to_string(),
            })
        })
        .collect()
}

/// Convert a stored message's text + optional base64 image/document JSON into the
/// API content shape. Returns plain text when there are no attachments; otherwise a
/// block list with the text first (if any), then images, then documents.
pub fn build_content(content: &str, images: Option<&str>, documents: Option<&str>) -> MessageContent {
    let has = |json: Option<&str>| json.is_some_and(|s| !s.is_empty());
    if !has(images) && !has(documents) {
        return MessageContent::Text(content.to_string());
    }

    let mut blocks = Vec::new();
    if !content.is_empty() {
        blocks.push(ContentBlock::Text {
            text: content.to_string(),
        });
    }
    blocks.extend(sources(images).into_iter().map(|source| ContentBlock::Image { source }));
    blocks.extend(sources(documents).into_iter().map(|source| ContentBlock::Document { source }));
    MessageContent::Blocks(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::ffi::OsStr;

    fn env_of(cmd: &Command, var: &str) -> Option<Option<String>> {
        cmd.as_std()
            .get_envs()
            .find(|(key, _)| *key == OsStr::new(var))
            .map(|(_, value)| value.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn subscription_profile_strips_every_inherited_credential() {
        let profile = Profile {
            config_dir: std::env::temp_dir().join("claude-lite-test-env"),
            api_key: None,
        };
        let cmd = command(&profile).unwrap();
        for var in AUTH_ENV {
            assert_eq!(env_of(&cmd, var), Some(None), "{var} must be removed");
        }
        assert_eq!(
            env_of(&cmd, "CLAUDE_CONFIG_DIR"),
            Some(Some(profile.config_dir.to_string_lossy().into_owned()))
        );
    }

    #[test]
    fn api_key_profile_sets_only_its_own_key() {
        let profile = Profile {
            config_dir: std::env::temp_dir().join("claude-lite-test-env"),
            api_key: Some("sk-test".into()),
        };
        let cmd = command(&profile).unwrap();
        assert_eq!(env_of(&cmd, "ANTHROPIC_API_KEY"), Some(Some("sk-test".into())));
        assert_eq!(env_of(&cmd, "ANTHROPIC_AUTH_TOKEN"), Some(None));
        assert_eq!(env_of(&cmd, "CLAUDE_CODE_OAUTH_TOKEN"), Some(None));
    }

    #[test]
    fn parse_line_reads_text_deltas() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}"#;
        assert_eq!(parse_line(line), Some(Event::Delta("Hello".into())));
    }

    #[test]
    fn parse_line_ignores_non_text_and_unknown_lines() {
        let thinking = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"thinking_delta","thinking":"hm"}}}"#;
        assert_eq!(parse_line(thinking), None);
        assert_eq!(parse_line(r#"{"type":"system","subtype":"init"}"#), None);
        assert_eq!(parse_line("No conversation found"), None);
    }

    #[test]
    fn parse_line_reads_results() {
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":false,"result":"hi"}"#),
            Some(Event::Done)
        );
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#),
            Some(Event::Failed("Not logged in".into()))
        );
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":true,"errors":["No conversation found"]}"#),
            Some(Event::Failed("No conversation found".into()))
        );
    }

    /// Talks to the real CLI and API: `cargo test -- --ignored`, with ANTHROPIC_API_KEY set.
    #[tokio::test]
    #[ignore]
    async fn real_cli_streams_resumes_and_takes_a_system_prompt() {
        let dir = std::env::temp_dir().join(format!("claude-lite-test-{}", uuid::Uuid::new_v4()));
        let profile = Profile {
            config_dir: dir.clone(),
            api_key: std::env::var("ANTHROPIC_API_KEY").ok(),
        };
        let say = |text: &str| MessageContent::Text(text.to_string());
        let id = uuid::Uuid::new_v4().to_string();

        let mut streamed = String::new();
        let first = run(
            &profile,
            &Session::New(id.clone()),
            "haiku",
            None,
            &say("Remember the word kumquat. Reply with OK."),
            |delta| streamed.push_str(delta),
        )
        .await
        .unwrap();
        assert!(!first.is_empty());
        assert_eq!(first, streamed);

        let second = run(
            &profile,
            &Session::Resume(id),
            "haiku",
            None,
            &say("Which word did I ask you to remember?"),
            |_| {},
        )
        .await
        .unwrap();
        assert!(second.to_lowercase().contains("kumquat"), "got: {second}");

        let pong = run(
            &profile,
            &Session::Ephemeral,
            "haiku",
            Some("Reply with the single word PONG and nothing else."),
            &say("hi"),
            |_| {},
        )
        .await
        .unwrap();
        assert!(pong.contains("PONG"), "got: {pong}");

        let missing = run(
            &profile,
            &Session::Resume(uuid::Uuid::new_v4().to_string()),
            "haiku",
            None,
            &say("hi"),
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(missing.message.contains("No conversation found"), "got: {}", missing.message);

        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn build_content_text_only_returns_text() {
        match build_content("hello", None, None) {
            MessageContent::Text(t) => assert_eq!(t, "hello"),
            _ => panic!("expected text content"),
        }
    }

    #[test]
    fn build_content_treats_empty_strings_as_no_attachments() {
        assert!(matches!(
            build_content("hi", Some(""), Some("")),
            MessageContent::Text(_)
        ));
    }

    #[test]
    fn build_content_puts_text_first_then_image_then_document() {
        let images = json!([{ "data": "AAAA", "media_type": "image/png" }]).to_string();
        let docs =
            json!([{ "data": "BBBB", "media_type": "application/pdf", "name": "f.pdf" }]).to_string();
        let v = serde_json::to_value(build_content("look", Some(&images), Some(&docs))).unwrap();
        assert_eq!(
            v,
            json!([
                { "type": "text", "text": "look" },
                { "type": "image", "source": { "type": "base64", "media_type": "image/png", "data": "AAAA" } },
                { "type": "document", "source": { "type": "base64", "media_type": "application/pdf", "data": "BBBB" } },
            ])
        );
    }

    #[test]
    fn build_content_omits_text_block_when_content_empty() {
        let docs = json!([{ "data": "BBBB", "media_type": "application/pdf" }]).to_string();
        let v = serde_json::to_value(build_content("", None, Some(&docs))).unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1);
        assert_eq!(v[0]["type"], "document");
    }

    #[test]
    fn build_content_skips_malformed_attachment_json() {
        let blocks = match build_content("", Some("not json"), None) {
            MessageContent::Blocks(b) => b,
            _ => panic!("expected blocks"),
        };
        assert!(blocks.is_empty());
    }
}
