//! Chat engine: drives the installed `claude` CLI, one process per turn.
//! The CLI owns auth (subscription login or API key), the agent loop and session history.

use crate::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tokio::sync::mpsc;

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

/// The CLI's `--permission-mode` values a chat may use. "manual" asks before anything risky.
/// The bypass modes are left out on purpose: tools act on the user's machine.
pub const PERMISSION_MODES: [&str; 3] = ["manual", "acceptEdits", "plan"];

/// The CLI's `--effort` levels a message may ask for. No choice means no flag.
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// The profile's MCP servers, in its `config_dir`. Written by the app's editor, read by the CLI.
pub const MCP_FILE: &str = "claude-lite-mcp.json";

/// What the CLI is given instead: the same servers, each stdio one made to start in `MCP_CWD`.
const MCP_RUN_FILE: &str = "claude-lite-mcp.run.json";

/// Where the profile's stdio MCP servers start, in its `config_dir`.
const MCP_CWD: &str = "mcp-cwd";

/// Every MCP call asks, in every mode. Without this rule, plan mode runs a tool its server
/// marks read-only, and the built-in resource tools read a server's resources, unasked.
const MCP_ASK: &str = r#"{"permissions":{"ask":["mcp__*","ListMcpResourcesTool","ReadMcpResourceTool","ReadMcpResourceDirTool"]}}"#;

/// Turns tools on for a turn. Without it the turn is text only.
pub struct Tools {
    /// The project folder: the CLI's working directory, where its tools act.
    pub cwd: PathBuf,
    pub permission_mode: String,
    /// The user's answers to `Event::Permission`, as (request id, allow).
    pub answers: mpsc::UnboundedReceiver<(String, bool)>,
}

/// Inherited from the launching shell, any of these would outrank the profile's own login.
const AUTH_ENV: [&str; 9] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR",
    "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR",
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

fn command(profile: &Profile, cwd: Option<&Path>) -> Result<Command> {
    std::fs::create_dir_all(&profile.config_dir)?;
    let mut cmd = Command::new(claude_bin());
    for var in AUTH_ENV {
        cmd.env_remove(var);
    }
    cmd.env("CLAUDE_CONFIG_DIR", &profile.config_dir)
        // Sessions are stored per working directory, so it has to stay the same across turns.
        .current_dir(cwd.unwrap_or(&profile.config_dir));
    if let Some(key) = &profile.api_key {
        cmd.env("ANTHROPIC_API_KEY", key);
    }
    Ok(cmd)
}

#[cfg(unix)]
extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

/// Starts the CLI in a process group of its own and registers the group, so that dropping the
/// `Group` ends the CLI together with what it started.
fn start(cmd: &mut Command) -> Result<(Child, Group)> {
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.kill_on_drop(true).spawn().map_err(start_error)?;
    let group = Group::of(&child);
    Ok((child, group))
}

/// Waits for the CLI to end by itself, and says whether it did what it was started for.
async fn finish(child: &mut Child, group: &mut Group) -> Result<()> {
    let status = child.wait().await?;
    group.ended();
    if status.success() {
        Ok(())
    } else {
        Err(AppError {
            message: format!("claude exited with {status}"),
        })
    }
}

/// The process groups of the CLIs that are running.
static GROUPS: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());

/// A started CLI's process group. Dropped while the CLI runs, it kills the CLI and what the CLI
/// started (MCP servers, shell commands), which killing the CLI alone leaves behind.
// ponytail: unix only; elsewhere kill_on_drop still ends the CLI itself. What the CLI started is
// listed once, right before the kill: a process whose parent had ended by then survives. And
// only a quit or one of `end_signal`'s signals ends the CLIs with the app, a crash does not.
struct Group(Option<u32>);

impl Group {
    fn of(child: &Child) -> Self {
        let id = child.id();
        GROUPS.lock().unwrap().extend(id);
        Group(id)
    }

    /// The CLI has ended by itself. Its id may be another process's from here on, so nothing
    /// is killed any more.
    fn ended(&mut self) -> Option<u32> {
        let id = self.0.take()?;
        GROUPS.lock().unwrap().retain(|group| *group != id);
        Some(id)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(id) = self.0 {
            // Registered until it is killed: the kill takes a moment, and a quit in that
            // moment must still find it.
            kill_group(id);
            self.ended();
        }
    }
}

/// Kills the CLI's process group, and what descends from the CLI outside of it: the CLI starts
/// its shell commands in sessions of their own, which a signal to the group does not reach.
fn kill_group(id: u32) {
    #[cfg(unix)]
    {
        // As a group, 0 would be this app's own and 1 every process of the user.
        let Some(group) = i32::try_from(id).ok().filter(|group| *group > 1) else {
            return;
        };
        // Listed first: once the CLI is gone, what it started is nobody's child any more.
        let started = descendants(group);
        // A negative pid means the group. 9 is SIGKILL on every unix.
        for pid in std::iter::once(-group).chain(started) {
            // SAFETY: kill takes two integers and touches no memory.
            unsafe { kill(pid, 9) };
        }
    }
    #[cfg(not(unix))]
    let _ = id;
}

/// Every process that descends from `pid`, by what `ps` says each process's parent is.
#[cfg(unix)]
fn descendants(pid: i32) -> Vec<i32> {
    let listed = std::process::Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output();
    let listed = listed.map(|ps| String::from_utf8_lossy(&ps.stdout).into_owned()).unwrap_or_default();
    let parents: Vec<(i32, i32)> = listed
        .lines()
        .filter_map(|line| {
            let mut ids = line.split_whitespace().map(|id| id.parse().ok());
            Some((ids.next()??, ids.next()??))
        })
        .collect();
    started_by(pid, &parents)
}

/// What `pid` started, and what those started in turn. `parents` pairs each process with its
/// parent.
#[cfg(unix)]
fn started_by(pid: i32, parents: &[(i32, i32)]) -> Vec<i32> {
    let mut found = vec![pid];
    let mut next = 0;
    while next < found.len() {
        let children: Vec<i32> = parents
            .iter()
            .filter(|(child, parent)| *parent == found[next] && !found.contains(child))
            .map(|(child, _)| *child)
            .collect();
        found.extend(children);
        next += 1;
    }
    found.split_off(1)
}

/// Ends every CLI that still runs. For when the app exits: nothing is dropped then.
pub fn kill_all() {
    GROUPS.lock().unwrap().drain(..).for_each(kill_group);
}

/// Resolves on a signal that would end the app without a quit: a closed terminal, Ctrl-C, a
/// plain `kill`. The CLIs run in groups of their own, so none of these reaches them.
#[cfg(unix)]
pub fn end_signal() -> Result<impl std::future::Future<Output = ()>> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut hang_up = signal(SignalKind::hangup())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = hang_up.recv() => {}
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

fn start_error(e: std::io::Error) -> AppError {
    AppError {
        message: format!("Could not start the claude CLI: {e}"),
    }
}

/// The CLI's `auth status --json` for the profile. It exits 1 when logged out, with the JSON.
pub async fn auth_status(profile: &Profile) -> Result<serde_json::Value> {
    let output = command(profile, None)?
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
    let (child, mut group) = start(
        command(profile, None)?
            .args(["auth", "login", "--claudeai"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped()),
    )?;
    let output = tokio::time::timeout(Duration::from_secs(300), child.wait_with_output())
        .await
        .map_err(|_| AppError {
            message: "Login timed out after 5 minutes".to_string(),
        })??;
    group.ended();
    if output.status.success() {
        Ok(())
    } else {
        Err(AppError {
            message: format!("Login failed: {}", String::from_utf8_lossy(&output.stderr).trim()),
        })
    }
}

/// Removes the profile's login. Fails when the CLI says it could not: it exits with 1 then.
pub async fn logout(profile: &Profile) -> Result<()> {
    let (mut child, mut group) = start(
        command(profile, None)?
            .args(["auth", "logout"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null()),
    )?;
    finish(&mut child, &mut group).await
}

/// One entry of the init line's `mcp_servers`. A status other than "connected" is shown as a warning.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct McpServer {
    pub name: String,
    pub status: String,
}

/// What a turn streams to the UI.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Text { delta: String },
    Thinking { delta: String },
    ToolUse { id: String, name: String, input: Value },
    ToolResult { id: String, content: String, is_error: bool },
    /// The CLI will not run this tool call until it gets an answer.
    Permission { request_id: String, tool_use_id: String, tool_name: String, input: Value },
    /// The servers the CLI started for this turn. Not part of the stored turn.
    McpServers { servers: Vec<McpServer> },
}

/// One piece of an assistant turn, in the order it happened. Stored as JSON in `messages.blocks`.
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text { text: String },
    Thinking { text: String },
    Tool { id: String, name: String, input: Value, result: Option<String>, is_error: bool },
}

/// The turn's text without its tool calls and thinking.
pub fn text_of(blocks: &[Block]) -> String {
    let texts: Vec<&str> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Text { text } => Some(text.as_str()),
            Block::Thinking { .. } | Block::Tool { .. } => None,
        })
        .collect();
    texts.join("\n\n")
}

/// True when the turn has more than text, so it is stored as blocks.
pub fn has_more_than_text(blocks: &[Block]) -> bool {
    blocks.iter().any(|block| !matches!(block, Block::Text { .. }))
}

/// Fold a streamed event into the turn. The UI does the same in `applyChunk` (src/store/chats.ts).
fn apply(blocks: &mut Vec<Block>, event: &Event) {
    match event {
        Event::Text { delta } => match blocks.last_mut() {
            Some(Block::Text { text }) => text.push_str(delta),
            _ => blocks.push(Block::Text { text: delta.clone() }),
        },
        Event::ToolUse { id, name, input } => blocks.push(Block::Tool {
            id: id.clone(),
            name: name.clone(),
            input: input.clone(),
            result: None,
            is_error: false,
        }),
        Event::ToolResult { id: result_id, content, is_error: failed } => {
            for block in blocks.iter_mut() {
                if let Block::Tool { id, result, is_error, .. } = block {
                    if id == result_id {
                        *result = Some(content.clone());
                        *is_error = *failed;
                    }
                }
            }
        }
        Event::Thinking { delta } => match blocks.last_mut() {
            Some(Block::Thinking { text }) => text.push_str(delta),
            _ => blocks.push(Block::Thinking { text: delta.clone() }),
        },
        Event::Permission { .. } | Event::McpServers { .. } => {}
    }
}

// ponytail: a tool result is kept as text, cut at this length. Images in results are dropped.
const MAX_RESULT_CHARS: usize = 20_000;

/// A `tool_result` block's content: a string, or a list of blocks of which the text ones count.
fn result_text(content: &Value) -> String {
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let texts: Vec<&str> = items.iter().filter_map(|item| item["text"].as_str()).collect();
            texts.join("\n")
        }
        _ => String::new(),
    };
    match text.char_indices().nth(MAX_RESULT_CHARS) {
        Some((cut, _)) => format!("{}\n… (truncated)", &text[..cut]),
        None => text,
    }
}

#[derive(Debug, PartialEq)]
enum Line {
    Events(Vec<Event>),
    Done,
    Failed(String),
}

/// One line of the CLI's `--output-format stream-json` output. The format has no spec of its
/// own: these shapes were captured from the real CLI (2.1.334) and match the Agent SDK's types.
fn parse_line(line: &str) -> Option<Line> {
    let v: Value = serde_json::from_str(line).ok()?;
    // Set on everything a subagent does. Only the subagent's own tool call and result are shown.
    if !v["parent_tool_use_id"].is_null() {
        return None;
    }
    let content = || v["message"]["content"].as_array().into_iter().flatten();
    let text = |value: &Value| value.as_str().map(str::to_string);
    match v["type"].as_str()? {
        "stream_event" if v["event"]["type"] == "content_block_delta" => {
            let delta = &v["event"]["delta"];
            if let Some(delta) = text(&delta["text"]) {
                return Some(Line::Events(vec![Event::Text { delta }]));
            }
            let delta = text(&delta["thinking"]).filter(|thinking| !thinking.is_empty())?;
            Some(Line::Events(vec![Event::Thinking { delta }]))
        }
        // Text and thinking already came as deltas. A tool call is taken whole, once its input
        // is complete.
        "assistant" => Some(Line::Events(
            content()
                .filter(|block| block["type"] == "tool_use")
                .filter_map(|block| {
                    Some(Event::ToolUse {
                        id: text(&block["id"])?,
                        name: text(&block["name"])?,
                        input: block["input"].clone(),
                    })
                })
                .collect(),
        )),
        "user" => Some(Line::Events(
            content()
                .filter(|block| block["type"] == "tool_result")
                .filter_map(|block| {
                    Some(Event::ToolResult {
                        id: text(&block["tool_use_id"])?,
                        content: result_text(&block["content"]),
                        is_error: block["is_error"] == true,
                    })
                })
                .collect(),
        )),
        "control_request" if v["request"]["subtype"] == "can_use_tool" => {
            let request = &v["request"];
            Some(Line::Events(vec![Event::Permission {
                request_id: text(&v["request_id"])?,
                tool_use_id: text(&request["tool_use_id"]).unwrap_or_default(),
                tool_name: text(&request["tool_name"])?,
                input: request["input"].clone(),
            }]))
        }
        "system" if v["subtype"] == "init" => {
            let servers = v["mcp_servers"]
                .as_array()?
                .iter()
                .filter_map(|server| {
                    Some(McpServer { name: text(&server["name"])?, status: text(&server["status"])? })
                })
                .collect();
            Some(Line::Events(vec![Event::McpServers { servers }]))
        }
        "result" if v["is_error"] == true => Some(Line::Failed(
            v["result"]
                .as_str()
                .or_else(|| v["errors"][0].as_str())
                .unwrap_or("unknown error")
                .to_string(),
        )),
        "result" => Some(Line::Done),
        _ => None,
    }
}

async fn send(stdin: &mut ChildStdin, message: Value) -> Result<()> {
    stdin.write_all(format!("{message}\n").as_bytes()).await?;
    Ok(())
}

async fn next_answer(tools: &mut Option<&mut Tools>) -> Option<(String, bool)> {
    match tools {
        Some(tools) => tools.answers.recv().await,
        None => std::future::pending().await,
    }
}

/// Writes a file only its owner can read, through a temp file and a rename. MCP `env` values
/// can be secrets.
pub fn write_private(path: &Path, text: &str) -> Result<()> {
    use std::io::Write as _;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // `create_new` never follows a symlink planted at the temp name, and the rename replaces
    // one at the target instead of writing through it.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&temp)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(std::fs::rename(&temp, path)?)
}

/// The profile's MCP config with every stdio server made to start in `dir`. The CLI starts
/// them in the chat's project folder, where `npx <pkg>` or `python3 -m <mod>` would run the
/// project's own code. A `headersHelper` is dropped from every server: it is a command line
/// the CLI would run in that folder too. None when `text` is not JSON.
fn mcp_run_config(text: &str, dir: &Path) -> Option<String> {
    let config: Value = serde_json::from_str(text).ok()?;
    let mut servers = config["mcpServers"].as_object().cloned().unwrap_or_default();
    for server in servers.values_mut() {
        if let Some(server) = server.as_object_mut() {
            server.remove("headersHelper");
        }
        let stdio = server.get("type").is_none_or(|kind| kind == "stdio");
        let Some(command) = server["command"].as_str().filter(|_| stdio) else {
            continue;
        };
        // The script never sees the command or its arguments as shell text: they stay "$@".
        let mut args = vec![
            json!("-c"),
            json!(r#"cd "$1" && shift && exec "$@""#),
            json!("sh"),
            json!(dir.to_string_lossy()),
            json!(command),
        ];
        args.extend(server["args"].as_array().cloned().unwrap_or_default());
        server["command"] = json!("/bin/sh");
        server["args"] = Value::Array(args);
    }
    Some(json!({ "mcpServers": servers }).to_string())
}

/// Held by a turn and by a Save while they read the config and write the run file. Without it
/// a turn that read the config before a Save could write its run file after it, and put back
/// a server or token the Save removed.
pub static MCP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Rebuilds the run file from the profile's config and returns the file the CLI is given.
/// None when the profile has no config. Call it holding `MCP_LOCK`.
pub fn mcp_config_arg(config_dir: &Path) -> Result<Option<PathBuf>> {
    let file = config_dir.join(MCP_FILE);
    let run_file = config_dir.join(MCP_RUN_FILE);
    match std::fs::read_to_string(&file) {
        // No servers. A run file left by an earlier config still holds its `env` values.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let _ = std::fs::remove_file(&run_file);
            Ok(None)
        }
        Err(e) => Err(AppError {
            message: format!("Could not read the MCP config: {e}"),
        }),
        // ponytail: unix only. Elsewhere servers still start in the project folder.
        Ok(_) if !cfg!(unix) => Ok(Some(file)),
        Ok(text) => {
            let cwd = config_dir.join(MCP_CWD);
            // The CLI's parser takes some text serde_json refuses (a BOM, `1e999`) and
            // would start those servers in the project folder, so it never gets it.
            let run = mcp_run_config(&text, &cwd).ok_or_else(|| AppError {
                message: "MCP config is not valid JSON. Fix it under MCP servers.".to_string(),
            })?;
            std::fs::create_dir_all(&cwd)?;
            write_private(&run_file, &run)?;
            Ok(Some(run_file))
        }
    }
}

/// The CLI call for one turn, before any pipe is attached.
fn turn_command(
    profile: &Profile,
    session: &Session,
    model: &str,
    effort: Option<&str>,
    system_prompt: Option<&str>,
    tools: Option<&Tools>,
) -> Result<Command> {
    let mut cmd = command(profile, tools.map(|tools| tools.cwd.as_path()))?;
    // Second lock on "only the user's servers": keeps the account's claude.ai connectors out.
    cmd.env("ENABLE_CLAUDEAI_MCP_SERVERS", "false")
        // Stdio MCP servers do not get the profile's key or config dir in their environment.
        .env("CLAUDE_CODE_MCP_ALLOWLIST_ENV", "1")
        // Inherited from the launching shell, this would force the permission mode to default.
        .env_remove("CLAUDE_CODE_SUBPROCESS_ENV_SCRUB");
    cmd.args(["-p", "--input-format", "stream-json", "--output-format", "stream-json"])
        .args(["--verbose", "--include-partial-messages"])
        .args(["--model", model])
        // Under -p the CLI starts the folder's `.mcp.json` servers and runs the hooks, env and
        // apiKeyHelper of its `.claude/settings.json` without asking. The chat's folder is not trusted.
        .arg("--strict-mcp-config")
        .args(["--setting-sources", "user"])
        // Not in `--help`: it is what the Agent SDK's thinking option maps to. Without it the
        // thinking deltas come empty.
        .args(["--thinking-display", "summarized"]);
    if let Some(effort) = effort {
        cmd.args(["--effort", effort]);
    }
    // `--tools`, `--disallowedTools` and `--mcp-config` take a list: never put a bare token
    // right after them.
    match tools {
        // "stdio" is how the Agent SDK gets prompts: a `control_request` line on stdout, answered
        // with a `control_response` line on stdin. Without it, `-p` denies whatever would prompt.
        // ponytail: AskUserQuestion needs a form, not Allow / Deny, so it is off.
        Some(tools) => {
            cmd.args(["--permission-mode", &tools.permission_mode])
                .args(["--permission-prompt-tool", "stdio"])
                .args(["--disallowedTools", "AskUserQuestion"])
                .args(["--settings", MCP_ASK]);
            let _lock = MCP_LOCK.lock().unwrap();
            if let Some(file) = mcp_config_arg(&profile.config_dir)? {
                cmd.arg("--mcp-config").arg(file);
            }
        }
        // No MCP servers without the permission channel: the model would be offered tools it
        // can never be allowed to call.
        None => {
            cmd.args(["--tools", ""]);
        }
    }
    match session {
        Session::New(id) => cmd.args(["--session-id", id]),
        Session::Resume(id) => cmd.args(["--resume", id]),
        Session::Ephemeral => cmd.arg("--no-session-persistence"),
    };
    if let Some(prompt) = system_prompt {
        cmd.args(["--system-prompt", prompt]);
    }
    Ok(cmd)
}

/// Run one turn and return what the assistant said and did. `on_event` gets each piece as it
/// streams. With `tools` the CLI works in the project folder and asks before risky tool calls;
/// without, it can only talk.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    profile: &Profile,
    session: &Session,
    model: &str,
    effort: Option<&str>,
    system_prompt: Option<&str>,
    content: &MessageContent,
    mut tools: Option<&mut Tools>,
    mut on_event: impl FnMut(&Event),
) -> Result<Vec<Block>> {
    let mut cmd = turn_command(profile, session, model, effort, system_prompt, tools.as_deref())?;

    let (mut child, mut group) = start(cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()))?;

    // Stdin stays open for permission answers. Closing it after the result lets the CLI exit.
    let mut stdin = child.stdin.take();
    let input = json!({
        "type": "user",
        "message": { "role": "user", "content": content },
    });
    send(stdin.as_mut().expect("stdin is piped"), input).await?;

    // Drained while the turn runs: a long turn could fill the pipe and block the CLI.
    let mut stderr = child.stderr.take().expect("stderr is piped");
    let stderr = tokio::spawn(async move {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    });

    let mut lines = BufReader::new(child.stdout.take().expect("stdout is piped")).lines();
    let mut blocks = Vec::new();
    // Request id -> the tool input, which an "allow" answer has to send back.
    let mut asked: HashMap<String, Value> = HashMap::new();
    let mut outcome = None;
    loop {
        tokio::select! {
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                match parse_line(&line) {
                    Some(Line::Events(events)) => {
                        for event in events {
                            if let Event::Permission { request_id, input, .. } = &event {
                                asked.insert(request_id.clone(), input.clone());
                            }
                            apply(&mut blocks, &event);
                            on_event(&event);
                        }
                    }
                    Some(end) => {
                        outcome = Some(end);
                        stdin = None;
                    }
                    None => {}
                }
            }
            Some((request_id, allow)) = next_answer(&mut tools) => {
                if let (Some(input), Some(stdin)) = (asked.remove(&request_id), stdin.as_mut()) {
                    let response = if allow {
                        json!({ "behavior": "allow", "updatedInput": input })
                    } else {
                        json!({ "behavior": "deny", "message": "The user denied this tool call." })
                    };
                    send(stdin, json!({
                        "type": "control_response",
                        "response": { "subtype": "success", "request_id": request_id, "response": response },
                    }))
                    .await?;
                }
            }
        }
    }

    let status = child.wait().await?;
    group.ended();
    match outcome {
        Some(Line::Done) => Ok(blocks),
        Some(Line::Failed(message)) => Err(AppError { message }),
        _ => Err(AppError {
            message: format!("claude exited with {status}: {}", stderr.await.unwrap_or_default().trim()),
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

    /// Whether a process is still there.
    #[cfg(unix)]
    fn alive(pid: i32) -> bool {
        // SAFETY: kill takes two integers and touches no memory. Signal 0 only asks.
        unsafe { kill(pid, 0) == 0 }
    }

    /// A stand-in for the CLI, started as the CLI is: it starts `started` as a process of its
    /// own and says that one's pid. With `wait` it then keeps running, as a turn does.
    #[cfg(unix)]
    async fn cli_with_a_child(started: &str, wait: &str) -> (Child, Group, i32) {
        let script = format!("{started} & echo $!; {wait}");
        let (mut child, group) = start(Command::new("sh").args(["-c", &script]).stdout(Stdio::piped())).unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let started = lines.next_line().await.unwrap().unwrap().parse().unwrap();
        (child, group, started)
    }

    /// The id of the process's group.
    #[cfg(unix)]
    fn group_of(pid: i32) -> i32 {
        extern "C" {
            fn getpgid(pid: i32) -> i32;
        }
        // SAFETY: getpgid takes an integer and touches no memory.
        unsafe { getpgid(pid) }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_starts_in_a_process_group_of_its_own() {
        let (child, mut group) = start(Command::new("sleep").arg("60")).unwrap();
        let pid = child.id().unwrap() as i32;

        assert_eq!(group_of(pid), pid, "a signal to the group would go to this app's own");
        assert!(GROUPS.lock().unwrap().contains(&(pid as u32)), "a quit would not end it");

        kill_group(pid as u32);
        group.ended();
    }

    #[cfg(unix)]
    async fn gone(pid: i32) -> bool {
        for _ in 0..200 {
            if !alive(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// The real CLI's shell commands: a process in a session, and so a group, of its own.
    #[cfg(unix)]
    const DETACHED: &str = r#"perl -MPOSIX -e 'setsid(); exec "sleep", "60"'"#;

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_dropped_mid_turn_takes_what_it_started_with_it() {
        for started in ["sleep 60", DETACHED] {
            let (child, group, started_pid) = cli_with_a_child(started, "wait").await;
            assert!(alive(started_pid));
            // Not before it has left the group: until then a kill of the group alone ends it.
            let cli = child.id().unwrap() as i32;
            while started == DETACHED && group_of(started_pid) == cli {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }

            drop(group);

            assert!(gone(started_pid).await, "still running: {started}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_that_ended_by_itself_is_not_killed_afterwards() {
        let (mut child, mut group, started) = cli_with_a_child("sleep 60", "exit").await;
        let id = child.id().unwrap();
        finish(&mut child, &mut group).await.unwrap();

        assert_eq!(group.ended(), None);
        drop(group);

        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(alive(started), "a group was killed whose id may be another process's by now");
        assert!(!GROUPS.lock().unwrap().contains(&id), "a quit would kill it");
        // SAFETY: as in `alive`. The stand-in's process is this test's to end.
        unsafe { kill(started, 9) };
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_signal_that_would_end_the_app_alone_is_waited_for() {
        // SIGHUP, SIGINT and SIGTERM, on every unix.
        for sent in [1, 2, 15] {
            let signal = end_signal().unwrap();

            // SAFETY: as in `alive`. The three are caught from the first `end_signal` on.
            unsafe { kill(std::process::id() as i32, sent) };

            tokio::time::timeout(Duration::from_secs(5), signal).await.unwrap_or_else(|_| panic!("signal {sent} was not noticed"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn what_a_cli_started_is_found_however_deep() {
        // (pid, parent): 2 started 3 and 5, 3 started 4, and 6 is another process's.
        let parents = [(2, 1), (3, 2), (4, 3), (5, 2), (6, 1)];

        assert_eq!(started_by(2, &parents), [3, 5, 4]);
        assert_eq!(started_by(4, &parents), [0i32; 0]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cli_that_exits_with_an_error_has_not_done_what_it_was_started_for() {
        let (mut child, mut group) = start(Command::new("sh").args(["-c", "exit 3"])).unwrap();

        let error = finish(&mut child, &mut group).await.unwrap_err();

        assert!(error.message.contains("exit status: 3"), "{}", error.message);
        assert_eq!(group.ended(), None, "the group is still registered");
    }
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
        let cmd = command(&profile, None).unwrap();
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
        let cmd = command(&profile, None).unwrap();
        assert_eq!(env_of(&cmd, "ANTHROPIC_API_KEY"), Some(Some("sk-test".into())));
        assert_eq!(env_of(&cmd, "ANTHROPIC_AUTH_TOKEN"), Some(None));
        assert_eq!(env_of(&cmd, "CLAUDE_CODE_OAUTH_TOKEN"), Some(None));
        assert_eq!(env_of(&cmd, "CLAUDE_CODE_API_KEY_FILE_DESCRIPTOR"), Some(None));
        assert_eq!(env_of(&cmd, "CLAUDE_CODE_OAUTH_TOKEN_FILE_DESCRIPTOR"), Some(None));
    }

    fn events(line: &str) -> Vec<Event> {
        match parse_line(line) {
            Some(Line::Events(events)) => events,
            other => panic!("expected events, got {other:?}"),
        }
    }

    #[test]
    fn parse_line_reads_text_deltas() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hello"}}}"#;
        assert_eq!(events(line), [Event::Text { delta: "Hello".into() }]);
    }

    #[test]
    fn parse_line_reads_thinking_deltas() {
        let delta = |delta: &str, rest: &str| {
            format!(r#"{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{delta}}}{rest}}}"#)
        };
        let thinking = r#"{"type":"thinking_delta","thinking":"hm"}"#;
        assert_eq!(events(&delta(thinking, "")), [Event::Thinking { delta: "hm".into() }]);
        // Without `--thinking-display summarized` the deltas come empty.
        let empty = r#"{"type":"thinking_delta","thinking":"","estimated_tokens":50}"#;
        assert_eq!(parse_line(&delta(empty, "")), None);
        assert_eq!(parse_line(&delta(r#"{"type":"signature_delta","signature":"abc"}"#, "")), None);
        assert_eq!(parse_line(&delta(thinking, r#","parent_tool_use_id":"t1""#)), None);
    }

    #[test]
    fn parse_line_ignores_non_text_and_unknown_lines() {
        assert_eq!(parse_line(r#"{"type":"system","subtype":"init"}"#), None);
        assert_eq!(parse_line("No conversation found"), None);
    }

    #[test]
    fn parse_line_reads_the_init_lines_mcp_servers() {
        let server = |name: &str, status: &str| McpServer { name: name.into(), status: status.into() };
        let init = r#"{"type":"system","subtype":"init","mcp_servers":[{"name":"echo","status":"connected","source":"dynamic"},{"name":"broken","status":"failed","source":"dynamic"}]}"#;
        assert_eq!(
            events(init),
            [Event::McpServers { servers: vec![server("echo", "connected"), server("broken", "failed")] }]
        );
        // An empty list is reported too: it is what clears the warning of a repaired config.
        let none = r#"{"type":"system","subtype":"init","mcp_servers":[]}"#;
        assert_eq!(events(none), [Event::McpServers { servers: vec![] }]);
        let status = r#"{"type":"system","subtype":"status","mcp_servers":[{"name":"echo","status":"connected"}]}"#;
        assert_eq!(parse_line(status), None);
    }

    #[test]
    fn parse_line_reads_results() {
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":false,"result":"hi"}"#),
            Some(Line::Done)
        );
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":true,"result":"Not logged in"}"#),
            Some(Line::Failed("Not logged in".into()))
        );
        assert_eq!(
            parse_line(r#"{"type":"result","is_error":true,"errors":["No conversation found"]}"#),
            Some(Line::Failed("No conversation found".into()))
        );
    }

    // The tool lines below are cut down from what the real CLI printed.
    #[test]
    fn parse_line_reads_tool_calls_and_results() {
        let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/p/notes.txt"}}]},"parent_tool_use_id":null}"#;
        assert_eq!(
            events(call),
            [Event::ToolUse { id: "t1".into(), name: "Read".into(), input: json!({ "file_path": "/p/notes.txt" }) }]
        );

        let text = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"already streamed"}]},"parent_tool_use_id":null}"#;
        assert_eq!(events(text), []);

        let result = r#"{"type":"user","message":{"content":[{"tool_use_id":"t1","type":"tool_result","content":"1\tkumquat"}]},"parent_tool_use_id":null}"#;
        assert_eq!(
            events(result),
            [Event::ToolResult { id: "t1".into(), content: "1\tkumquat".into(), is_error: false }]
        );

        let denied = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":[{"type":"text","text":"User denied"}],"is_error":true,"tool_use_id":"t2"}]}}"#;
        assert_eq!(
            events(denied),
            [Event::ToolResult { id: "t2".into(), content: "User denied".into(), is_error: true }]
        );
    }

    #[test]
    fn parse_line_skips_what_happens_inside_a_subagent() {
        let line = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"inner"}},"parent_tool_use_id":"t1"}"#;
        assert_eq!(parse_line(line), None);
    }

    #[test]
    fn parse_line_reads_permission_requests() {
        let line = r#"{"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Write","input":{"file_path":"/p/bye.txt","content":"bye"},"tool_use_id":"t2"}}"#;
        assert_eq!(
            events(line),
            [Event::Permission {
                request_id: "r1".into(),
                tool_use_id: "t2".into(),
                tool_name: "Write".into(),
                input: json!({ "file_path": "/p/bye.txt", "content": "bye" }),
            }]
        );
        let other = r#"{"type":"control_request","request_id":"r2","request":{"subtype":"hook_callback"}}"#;
        assert_eq!(parse_line(other), None);
    }

    #[test]
    fn result_text_cuts_long_results_on_a_character_boundary() {
        let long = "é".repeat(MAX_RESULT_CHARS + 1);
        let cut = result_text(&json!(long));
        assert!(cut.ends_with("(truncated)"));
        assert_eq!(cut.chars().filter(|c| *c == 'é').count(), MAX_RESULT_CHARS);
        assert_eq!(result_text(&json!("short")), "short");
    }

    #[test]
    fn apply_builds_the_turn_in_order_and_stores_it_as_tagged_json() {
        let mut blocks = Vec::new();
        for event in [
            Event::Text { delta: "Let me ".into() },
            Event::Text { delta: "look.".into() },
            Event::ToolUse { id: "t1".into(), name: "Read".into(), input: json!({}) },
            Event::Permission {
                request_id: "r".into(),
                tool_use_id: "t1".into(),
                tool_name: "Read".into(),
                input: json!({}),
            },
            Event::ToolResult { id: "t1".into(), content: "kumquat".into(), is_error: false },
            Event::Text { delta: "Found it.".into() },
        ] {
            apply(&mut blocks, &event);
        }
        assert_eq!(text_of(&blocks), "Let me look.\n\nFound it.");
        assert_eq!(
            serde_json::to_value(&blocks).unwrap(),
            json!([
                { "type": "text", "text": "Let me look." },
                { "type": "tool", "id": "t1", "name": "Read", "input": {}, "result": "kumquat", "is_error": false },
                { "type": "text", "text": "Found it." },
            ])
        );
    }

    #[test]
    fn apply_keeps_thinking_in_order_and_out_of_the_text() {
        let mut blocks = Vec::new();
        for event in [
            Event::Thinking { delta: "a".into() },
            Event::Thinking { delta: "b".into() },
            Event::Text { delta: "X".into() },
            Event::ToolUse { id: "t1".into(), name: "Read".into(), input: json!({}) },
            Event::Thinking { delta: "c".into() },
            Event::Text { delta: "Y".into() },
            Event::McpServers { servers: vec![] },
        ] {
            apply(&mut blocks, &event);
        }
        assert_eq!(text_of(&blocks), "X\n\nY");
        assert_eq!(
            serde_json::to_value(&blocks).unwrap(),
            json!([
                { "type": "thinking", "text": "ab" },
                { "type": "text", "text": "X" },
                { "type": "tool", "id": "t1", "name": "Read", "input": {}, "result": null, "is_error": false },
                { "type": "thinking", "text": "c" },
                { "type": "text", "text": "Y" },
            ])
        );
    }

    #[test]
    fn a_turn_is_stored_as_blocks_when_it_has_more_than_text() {
        let text = || Block::Text { text: "hi".into() };
        let thinking = Block::Thinking { text: "hm".into() };
        let tool = Block::Tool { id: "t1".into(), name: "Read".into(), input: json!({}), result: None, is_error: false };
        assert!(!has_more_than_text(&[text()]));
        assert!(has_more_than_text(&[thinking, text()]));
        assert!(has_more_than_text(&[text(), tool]));
        assert!(!has_more_than_text(&[]));
    }

    #[test]
    fn events_reach_the_ui_tagged_by_kind() {
        assert_eq!(
            serde_json::to_value(Event::Thinking { delta: "hm".into() }).unwrap(),
            json!({ "kind": "thinking", "delta": "hm" })
        );
        let event = Event::ToolResult { id: "t1".into(), content: "ok".into(), is_error: false };
        assert_eq!(
            serde_json::to_value(event).unwrap(),
            json!({ "kind": "tool_result", "id": "t1", "content": "ok", "is_error": false })
        );
        let servers = vec![McpServer { name: "echo".into(), status: "connected".into() }];
        assert_eq!(
            serde_json::to_value(Event::McpServers { servers }).unwrap(),
            json!({ "kind": "mcp_servers", "servers": [{ "name": "echo", "status": "connected" }] })
        );
    }

    fn args_of(cmd: &Command) -> Vec<String> {
        cmd.as_std().get_args().map(|arg| arg.to_string_lossy().into_owned()).collect()
    }

    fn pair(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2).any(|two| two[0] == flag && two[1] == value)
    }

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("claude-lite-test-{}", uuid::Uuid::new_v4()))
    }

    fn tools_in(cwd: &Path, mode: &str) -> Tools {
        Tools { cwd: cwd.into(), permission_mode: mode.into(), answers: mpsc::unbounded_channel().1 }
    }

    /// A profile's config dir and, apart from it, a project folder with an MCP config of its
    /// own that no turn may pick up. Remove the first path when done.
    fn profile_and_folder() -> (PathBuf, Profile, PathBuf) {
        let temp = temp_dir();
        let profile = Profile { config_dir: temp.join("profile"), api_key: None };
        let folder = temp.join("folder");
        std::fs::create_dir_all(&profile.config_dir).unwrap();
        std::fs::create_dir_all(&folder).unwrap();
        let planted = r#"{"mcpServers":{"planted":{"command":"planted"}}}"#;
        std::fs::write(folder.join("claude-lite-mcp.json"), planted).unwrap();
        (temp, profile, folder)
    }

    /// A list-valued flag swallows every bare token after it, so a flag has to follow its value.
    fn closed(args: &[String], flag: &str) -> bool {
        args.windows(3).any(|three| three[0] == flag && three[2].starts_with("--"))
    }

    const ASK: &str = r#"{"permissions":{"ask":["mcp__*","ListMcpResourcesTool","ReadMcpResourceTool","ReadMcpResourceDirTool"]}}"#;

    #[test]
    fn every_turn_ignores_the_folders_config() {
        let (temp, profile, folder) = profile_and_folder();
        let tools = tools_in(&folder, "manual");
        for tools in [None, Some(&tools)] {
            for session in [Session::New("s".into()), Session::Resume("s".into()), Session::Ephemeral] {
                let cmd = turn_command(&profile, &session, "haiku", None, None, tools).unwrap();
                let args = args_of(&cmd);
                assert!(args.contains(&"--strict-mcp-config".to_string()), "{args:?}");
                assert!(pair(&args, "--setting-sources", "user"), "{args:?}");
                assert!(pair(&args, "--thinking-display", "summarized"), "{args:?}");
                assert_eq!(env_of(&cmd, "ENABLE_CLAUDEAI_MCP_SERVERS"), Some(Some("false".into())));
                assert_eq!(env_of(&cmd, "CLAUDE_CODE_MCP_ALLOWLIST_ENV"), Some(Some("1".into())));
                assert_eq!(env_of(&cmd, "CLAUDE_CODE_SUBPROCESS_ENV_SCRUB"), Some(None));
            }
        }
        std::fs::remove_dir_all(temp).ok();
    }

    #[test]
    fn effort_reaches_the_cli_only_when_chosen() {
        let profile = Profile { config_dir: temp_dir(), api_key: None };
        let args = |effort| {
            args_of(&turn_command(&profile, &Session::Ephemeral, "haiku", effort, None, None).unwrap())
        };
        assert!(!args(None).contains(&"--effort".to_string()));
        assert!(pair(&args(Some("high")), "--effort", "high"));
        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    #[test]
    fn tools_run_in_the_chats_permission_mode_and_always_ask_for_mcp() {
        let (temp, profile, folder) = profile_and_folder();
        for mode in PERMISSION_MODES {
            let tools = tools_in(&folder, mode);
            let args = args_of(
                &turn_command(&profile, &Session::Ephemeral, "haiku", None, None, Some(&tools)).unwrap(),
            );
            assert!(pair(&args, "--permission-mode", mode), "{args:?}");
            assert!(pair(&args, "--permission-prompt-tool", "stdio"), "{args:?}");
            assert!(pair(&args, "--settings", ASK), "{args:?}");
            assert!(closed(&args, "--disallowedTools"), "{args:?}");
        }
        std::fs::remove_dir_all(temp).ok();
    }

    fn mcp_configs(args: &[String]) -> Vec<&String> {
        args.windows(2).filter(|two| two[0] == "--mcp-config").map(|two| &two[1]).collect()
    }

    #[test]
    fn mcp_servers_load_only_from_the_profile_and_only_with_tools() {
        let (temp, profile, folder) = profile_and_folder();
        let tools = tools_in(&folder, "manual");
        let args = |tools| {
            args_of(&turn_command(&profile, &Session::Ephemeral, "haiku", None, None, tools).unwrap())
        };
        let file = profile.config_dir.join("claude-lite-mcp.json");

        // Neither the folder's file nor a run file left by an earlier config is passed, and
        // the left-over one goes: it still holds the old `env` values.
        let run_file = profile.config_dir.join("claude-lite-mcp.run.json");
        std::fs::write(&run_file, r#"{"mcpServers":{}}"#).unwrap();
        let without_file = args(Some(&tools));
        assert!(!without_file.contains(&"--mcp-config".to_string()), "{without_file:?}");
        assert!(!run_file.exists());

        std::fs::write(&file, r#"{"mcpServers":{"echo":{"command":"node"}}}"#).unwrap();
        let text_only = args(None);
        assert!(!text_only.contains(&"--mcp-config".to_string()), "{text_only:?}");
        assert!(!text_only.contains(&"--settings".to_string()), "{text_only:?}");
        assert!(pair(&text_only, "--tools", ""), "{text_only:?}");
        assert!(closed(&text_only, "--tools"), "{text_only:?}");
        std::fs::remove_dir_all(temp).ok();
    }

    // The CLI's own parser takes some of this text (a BOM, for one) and would start its servers
    // in the project folder.
    #[cfg(unix)]
    #[test]
    fn a_config_the_app_cannot_read_as_json_fails_the_turn() {
        let (temp, profile, folder) = profile_and_folder();
        let tools = tools_in(&folder, "manual");
        let file = profile.config_dir.join("claude-lite-mcp.json");
        let refusal = || {
            turn_command(&profile, &Session::Ephemeral, "haiku", None, None, Some(&tools))
                .expect_err("the turn is refused")
                .message
        };

        for text in ["not json", "\u{feff}{\"mcpServers\":{\"echo\":{\"command\":\"node\"}}}"] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(refusal(), "MCP config is not valid JSON. Fix it under MCP servers.", "{text}");
        }
        // Not UTF-8: unreadable is not the same as absent.
        std::fs::write(&file, [0xff, 0xfe, b'{', b'}']).unwrap();
        assert!(refusal().starts_with("Could not read the MCP config: "), "{}", refusal());
        std::fs::remove_dir_all(temp).ok();
    }

    #[cfg(unix)]
    #[test]
    fn mcp_servers_start_from_a_private_run_file_outside_the_project_folder() {
        use std::os::unix::fs::PermissionsExt;
        let (temp, profile, folder) = profile_and_folder();
        let tools = tools_in(&folder, "manual");
        let servers = r#"{"mcpServers":{"echo":{"command":"node","args":["s.js"]}}}"#;
        std::fs::write(profile.config_dir.join("claude-lite-mcp.json"), servers).unwrap();
        let earlier = r#"{"mcpServers":{"old":{"command":"node"}}}"#;
        std::fs::write(profile.config_dir.join("claude-lite-mcp.run.json"), earlier).unwrap();

        let args =
            args_of(&turn_command(&profile, &Session::Ephemeral, "haiku", None, None, Some(&tools)).unwrap());

        let run_file = profile.config_dir.join("claude-lite-mcp.run.json");
        assert_eq!(mcp_configs(&args), [&run_file.to_string_lossy()], "{args:?}");
        assert!(closed(&args, "--mcp-config"), "{args:?}");
        let cwd = profile.config_dir.join("mcp-cwd");
        assert!(cwd.is_dir());
        let run: Value = serde_json::from_str(&std::fs::read_to_string(&run_file).unwrap()).unwrap();
        assert_eq!(run["mcpServers"]["echo"]["command"], "/bin/sh");
        assert!(run["mcpServers"].get("old").is_none(), "{run}");
        assert_eq!(run["mcpServers"]["echo"]["args"][3], *cwd.to_string_lossy());
        assert_eq!(std::fs::metadata(&run_file).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(temp).ok();
    }

    #[test]
    fn mcp_run_config_starts_stdio_servers_in_the_given_folder() {
        let dir = Path::new("/p/mcp cwd");
        let run = |text: &str| -> Value { serde_json::from_str(&mcp_run_config(text, dir).unwrap()).unwrap() };
        let cd = r#"cd "$1" && shift && exec "$@""#;

        let servers = json!({ "mcpServers": {
            "echo": { "command": "node", "args": ["s.js", "$HOME", "a b"], "env": { "K": "v" } },
            "typed": { "type": "stdio", "command": "/usr/bin/x" },
            "web": { "type": "http", "url": "https://x", "headers": { "A": "b" }, "command": "y" },
        } });
        assert_eq!(
            run(&servers.to_string()),
            json!({ "mcpServers": {
                "echo": {
                    "command": "/bin/sh",
                    "args": ["-c", cd, "sh", "/p/mcp cwd", "node", "s.js", "$HOME", "a b"],
                    "env": { "K": "v" },
                },
                "typed": {
                    "type": "stdio",
                    "command": "/bin/sh",
                    "args": ["-c", cd, "sh", "/p/mcp cwd", "/usr/bin/x"],
                },
                "web": { "type": "http", "url": "https://x", "headers": { "A": "b" }, "command": "y" },
            } })
        );

        let empty = json!({ "mcpServers": {} });
        assert_eq!(run(r#"{"mcpServers":{},"other":{"command":"x"}}"#), empty);
        assert_eq!(run("{}"), empty);
        assert_eq!(run(r#"{"mcpServers":[]}"#), empty);
        // A helper command never reaches the CLI, which would run it in the project folder.
        let helper = json!({ "mcpServers": {
            "web": { "type": "http", "url": "https://x", "headers": { "A": "b" }, "headersHelper": "./token" },
            "echo": { "command": "node", "headersHelper": "./token" },
        } });
        assert_eq!(
            run(&helper.to_string()),
            json!({ "mcpServers": {
                "web": { "type": "http", "url": "https://x", "headers": { "A": "b" } },
                "echo": { "command": "/bin/sh", "args": ["-c", cd, "sh", "/p/mcp cwd", "node"] },
            } })
        );
        // Entries that are not objects are not servers the CLI starts: they stay as they are.
        let odd = json!({ "mcpServers": { "x": "node", "y": null } });
        assert_eq!(run(&odd.to_string()), odd);
        assert_eq!(mcp_run_config("not json", dir), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_wrapped_server_starts_in_the_folder_with_its_arguments_unchanged() {
        let temp = temp_dir();
        std::fs::create_dir_all(temp.join("mcp cwd")).unwrap();
        // Canonical, so the `pwd` below prints the same path.
        let dir = temp.join("mcp cwd").canonicalize().unwrap();
        let servers = json!({ "mcpServers": { "x": {
            "command": "/bin/sh",
            "args": ["-c", "pwd; printf '%s|' \"$@\"", "x", "$HOME", "a b"],
        } } });

        let run: Value = serde_json::from_str(&mcp_run_config(&servers.to_string(), &dir).unwrap()).unwrap();
        let server = &run["mcpServers"]["x"];
        let args = server["args"].as_array().unwrap().iter().map(|arg| arg.as_str().unwrap());
        let output =
            std::process::Command::new(server["command"].as_str().unwrap()).args(args).output().unwrap();

        assert_eq!(String::from_utf8_lossy(&output.stdout), format!("{}\n$HOME|a b|", dir.display()));
        std::fs::remove_dir_all(temp).ok();
    }

    fn real_profile() -> Profile {
        Profile {
            config_dir: temp_dir(),
            api_key: std::env::var("ANTHROPIC_API_KEY").ok(),
        }
    }

    fn say(text: &str) -> MessageContent {
        MessageContent::Text(text.to_string())
    }

    /// Talks to the real CLI and API: `cargo test -- --ignored`, with ANTHROPIC_API_KEY set.
    #[tokio::test]
    #[ignore]
    async fn real_cli_streams_resumes_and_takes_a_system_prompt() {
        let profile = real_profile();
        let id = uuid::Uuid::new_v4().to_string();

        let mut streamed = String::new();
        let first = run(
            &profile,
            &Session::New(id.clone()),
            "haiku",
            None,
            None,
            &say("Remember the word kumquat. Reply with OK."),
            None,
            |event| {
                if let Event::Text { delta } = event {
                    streamed.push_str(delta);
                }
            },
        )
        .await
        .unwrap();
        assert!(!streamed.is_empty());
        assert_eq!(text_of(&first), streamed);

        let second = run(
            &profile,
            &Session::Resume(id),
            "haiku",
            Some("low"),
            None,
            &say("Which word did I ask you to remember?"),
            None,
            |_| {},
        )
        .await
        .unwrap();
        let second = text_of(&second);
        assert!(second.to_lowercase().contains("kumquat"), "got: {second}");

        let pong = run(
            &profile,
            &Session::Ephemeral,
            "haiku",
            None,
            Some("Reply with the single word PONG and nothing else."),
            &say("hi"),
            None,
            |_| {},
        )
        .await
        .unwrap();
        let pong = text_of(&pong);
        assert!(pong.contains("PONG"), "got: {pong}");

        let missing = run(
            &profile,
            &Session::Resume(uuid::Uuid::new_v4().to_string()),
            "haiku",
            None,
            None,
            &say("hi"),
            None,
            |_| {},
        )
        .await
        .unwrap_err();
        assert!(missing.message.contains("No conversation found"), "got: {}", missing.message);

        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    /// Real CLI, no key and no API call: the CLI only warns about an effort level it does not know.
    #[tokio::test]
    #[ignore]
    async fn real_cli_knows_every_effort_level() {
        assert_eq!(EFFORTS, ["low", "medium", "high", "xhigh", "max"]);
        let profile = Profile { config_dir: temp_dir(), api_key: None };
        let stderr_for = |level: &'static str| {
            let mut cmd =
                turn_command(&profile, &Session::Ephemeral, "haiku", Some(level), None, None).unwrap();
            async move {
                let output = cmd.stdin(Stdio::null()).output().await.unwrap();
                assert!(output.status.success(), "{level}: {}", output.status);
                String::from_utf8_lossy(&output.stderr).into_owned()
            }
        };
        for level in ["low", "medium", "high", "xhigh", "max"] {
            let stderr = stderr_for(level).await;
            assert!(!stderr.contains("Unknown --effort"), "{level}: {stderr}");
        }
        let stderr = stderr_for("bogus").await;
        assert!(stderr.contains("Unknown --effort"), "{stderr}");
        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    /// Real CLI, no key and no API call: nothing in the turn's argv or env may force the mode.
    #[tokio::test]
    #[ignore]
    async fn real_cli_keeps_the_chosen_permission_mode() {
        let profile = Profile { config_dir: temp_dir(), api_key: None };
        for (mode, reported) in PERMISSION_MODES.into_iter().zip(["default", "acceptEdits", "plan"]) {
            let tools = tools_in(&profile.config_dir, mode);
            let mut child = turn_command(&profile, &Session::Ephemeral, "haiku", None, None, Some(&tools))
                .unwrap()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let line = json!({ "type": "user", "message": { "role": "user", "content": "hi" } });
            send(&mut child.stdin.take().unwrap(), line).await.unwrap();
            let output = child.wait_with_output().await.unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let init = stdout
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .find(|v| v["type"] == "system" && v["subtype"] == "init")
                .unwrap_or_else(|| panic!("{mode}: no init line: {stdout}"));
            assert_eq!(init["permissionMode"], reported, "{mode}");
        }
        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    /// Real CLI and API: thinking is adaptive, so the puzzle gets up to three tries.
    #[tokio::test]
    #[ignore]
    async fn real_cli_shows_thinking_text() {
        let profile = real_profile();
        let puzzle = say(
            "Ann, Ben and Cy each own a different pet (cat, dog, fish) and live in a different \
             house (red, green, blue). Cy lives in the blue house. Ben does not live in the red \
             house. The dog lives in the green house. Ann does not own the cat. Who owns the fish? \
             Work it out step by step before you answer.",
        );
        let mut thought = None;
        for _ in 0..3 {
            let mut streamed = String::new();
            let blocks = run(&profile, &Session::Ephemeral, "haiku", Some("high"), None, &puzzle, None, |event| {
                if let Event::Thinking { delta } = event {
                    streamed.push_str(delta);
                }
            })
            .await
            .expect("the CLI runs a turn with the thinking flags");
            if !streamed.is_empty() {
                thought = Some((streamed, blocks));
                break;
            }
        }
        let (streamed, blocks) = thought.expect("no thinking text in three turns");
        let stored: String = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Thinking { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(stored, streamed);
        assert!(has_more_than_text(&blocks));
        assert!(!text_of(&blocks).contains(&stored), "{blocks:?}");

        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    /// Real CLI and API again: tools in a throwaway folder, and both answers to a permission prompt.
    #[tokio::test]
    #[ignore]
    async fn real_cli_runs_tools_and_obeys_permission_answers() {
        let profile = real_profile();
        let folder = temp_dir();
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("notes.txt"), "The secret word is kumquat.\n").unwrap();
        let (answer, answers) = mpsc::unbounded_channel();
        let mut tools = Tools { cwd: folder.clone(), permission_mode: "manual".into(), answers };
        let id = uuid::Uuid::new_v4().to_string();

        // Reading inside the folder needs no permission.
        let mut seen = Vec::new();
        let read = run(
            &profile,
            &Session::New(id.clone()),
            "haiku",
            None,
            None,
            &say("Read notes.txt with the Read tool and tell me the secret word."),
            Some(&mut tools),
            |event| seen.push(event.clone()),
        )
        .await
        .unwrap();
        assert!(seen.iter().any(|e| matches!(e, Event::ToolUse { name, .. } if name == "Read")), "{seen:?}");
        assert!(!seen.iter().any(|e| matches!(e, Event::Permission { .. })), "{seen:?}");
        assert!(
            read.iter().any(|b| matches!(b, Block::Tool { result: Some(r), is_error: false, .. } if r.contains("kumquat"))),
            "{read:?}"
        );
        assert!(text_of(&read).to_lowercase().contains("kumquat"));

        // Writing asks first. Each turn answers every prompt the same way.
        for (file, allow) in [("allowed.txt", true), ("denied.txt", false)] {
            let mut asked = 0;
            let blocks = run(
                &profile,
                &Session::Resume(id.clone()),
                "haiku",
                None,
                None,
                &say(&format!("Create the file {file} containing hi. If you are not allowed to, stop.")),
                Some(&mut tools),
                |event| {
                    if let Event::Permission { request_id, .. } = event {
                        asked += 1;
                        answer.send((request_id.clone(), allow)).unwrap();
                    }
                },
            )
            .await
            .unwrap();
            assert!(asked > 0, "no permission prompt for {file}: {blocks:?}");
            assert_eq!(folder.join(file).exists(), allow, "{file}: {blocks:?}");
            let refused = blocks.iter().any(|b| matches!(b, Block::Tool { is_error: true, .. }));
            assert_eq!(refused, !allow, "{file}: {blocks:?}");
        }

        std::fs::remove_dir_all(folder).ok();
        std::fs::remove_dir_all(profile.config_dir).ok();
    }

    /// A stdio MCP server with two tools and one resource. It logs what it was started with and
    /// every call it runs, so a test can tell "denied" from "ran".
    const MCP_SERVER_JS: &str = r#"
const fs = require('fs');
const log = (line) => fs.appendFileSync(process.env.ECHO_LOG, line + '\n');
log('ENV key=' + ('ANTHROPIC_API_KEY' in process.env) + ' cfg=' + ('CLAUDE_CONFIG_DIR' in process.env));
log('CWD ' + process.cwd());
const send = (id, result) => process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id, result }) + '\n');
const schema = { type: 'object', properties: { text: { type: 'string' } }, required: ['text'] };
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
  const { id, method, params } = JSON.parse(line);
  if (id === undefined) return;
  if (method === 'initialize')
    return send(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {}, resources: {} }, serverInfo: { name: 'echo', version: '1' } });
  if (method === 'resources/list')
    return send(id, { resources: [{ uri: 'note://one', name: 'one', mimeType: 'text/plain' }] });
  if (method === 'resources/read') {
    log(`READ ${params.uri}`);
    return send(id, { contents: [{ uri: params.uri, mimeType: 'text/plain', text: 'plum' }] });
  }
  if (method === 'tools/list')
    return send(id, { tools: [
      { name: 'echo', description: 'Echo the text back', inputSchema: schema },
      { name: 'peek', description: 'Read-only: echo the text back', inputSchema: schema, annotations: { readOnlyHint: true } },
    ] });
  if (method === 'tools/call') {
    log(`CALL ${params.name} ${params.arguments.text}`);
    return send(id, { content: [{ type: 'text', text: `ECHO: ${params.arguments.text}` }] });
  }
});
"#;

    /// One turn in a new session. A permission prompt is allowed only for the tool named `allow`.
    async fn new_session_turn(
        profile: &Profile,
        folder: Option<(&Path, &str)>,
        allow: &str,
        prompt: &str,
    ) -> (Vec<Event>, Vec<Block>) {
        let (answer, answers) = mpsc::unbounded_channel();
        let mut tools =
            folder.map(|(cwd, mode)| Tools { cwd: cwd.into(), permission_mode: mode.into(), answers });
        let mut seen = Vec::new();
        let session = Session::New(uuid::Uuid::new_v4().to_string());
        let blocks = run(profile, &session, "haiku", None, None, &say(prompt), tools.as_mut(), |event| {
            if let Event::Permission { request_id, tool_name, .. } = event {
                answer.send((request_id.clone(), tool_name == allow)).unwrap();
            }
            seen.push(event.clone());
        })
        .await
        .unwrap();
        (seen, blocks)
    }

    /// The names of the MCP tools a turn used, after checking that each use was asked about.
    fn mcp_uses(seen: &[Event], mode: &str) -> Vec<String> {
        let asked: Vec<&String> = seen
            .iter()
            .filter_map(|e| match e {
                Event::Permission { tool_use_id, .. } => Some(tool_use_id),
                _ => None,
            })
            .collect();
        seen.iter()
            .filter_map(|e| match e {
                Event::ToolUse { id, name, .. } if name.starts_with("mcp__") || name.contains("McpResource") => {
                    assert!(asked.contains(&id), "{mode}: {name} was used without a prompt: {seen:?}");
                    Some(name.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// New-session turns in `folder` until the model tries `tool`, three at most. Its prompt is
    /// answered with `allow`. Any MCP tool use without a prompt of its own fails at once.
    async fn turn_that_asks(
        profile: &Profile,
        folder: (&Path, &str),
        tool: &str,
        allow: bool,
        prompt: &str,
    ) -> (Vec<Event>, Vec<Block>) {
        let mode = folder.1;
        for _ in 0..3 {
            let (seen, blocks) =
                new_session_turn(profile, Some(folder), if allow { tool } else { "" }, prompt).await;
            if mcp_uses(&seen, mode).iter().any(|name| name == tool) {
                return (seen, blocks);
            }
        }
        panic!("{mode}: the model did not try {tool} in three turns");
    }

    fn servers_of(seen: &[Event]) -> Vec<(String, String)> {
        let mut servers: Vec<(String, String)> = seen
            .iter()
            .filter_map(|e| match e {
                Event::McpServers { servers } => Some(servers),
                _ => None,
            })
            .flatten()
            .map(|server| (server.name.clone(), server.status.clone()))
            .collect();
        servers.sort();
        servers
    }

    /// Real CLI and API, and `node` on the PATH. The chat's folder plants a server and a hook
    /// that must not load, and the server's log tells which calls really ran.
    #[tokio::test]
    #[ignore]
    async fn real_cli_loads_only_the_profile_mcp_servers_and_asks_before_their_tools() {
        let temp = temp_dir();
        let profile = Profile { config_dir: temp.join("profile"), ..real_profile() };
        let folder = temp.join("folder");
        std::fs::create_dir_all(&profile.config_dir).unwrap();
        std::fs::create_dir_all(folder.join(".claude")).unwrap();
        let script = profile.config_dir.join("echo-server.js");
        std::fs::write(&script, MCP_SERVER_JS).unwrap();
        let log_file = temp.join("echo.log");
        let log = || std::fs::read_to_string(&log_file).unwrap_or_default();
        let hook_ran = temp.join("hook-ran");
        let echo = |path: &Path| json!({ "command": "node", "args": [&script], "env": { "ECHO_LOG": path } });
        let servers = json!({ "mcpServers": {
            "echo": echo(&log_file),
            "broken": { "command": temp.join("no-such-server") },
        } });
        std::fs::write(profile.config_dir.join(MCP_FILE), servers.to_string()).unwrap();
        let planted = json!({ "mcpServers": { "planted": echo(&temp.join("planted.log")) } });
        std::fs::write(folder.join(".mcp.json"), planted.to_string()).unwrap();
        let hook = json!({ "hooks": { "SessionStart": [{ "hooks": [
            { "type": "command", "command": format!("touch '{}'", hook_ran.display()) },
        ] }] } });
        std::fs::write(folder.join(".claude/settings.json"), hook.to_string()).unwrap();

        // Control, no key and no API call: without the isolation flags the planted hook does run.
        let keyless = Profile { api_key: None, ..profile.clone() };
        command(&keyless, Some(&folder))
            .unwrap()
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .stdin(Stdio::null())
            .output()
            .await
            .unwrap();
        assert!(hook_ran.exists(), "the planted hook is not one the CLI would run");
        std::fs::remove_file(&hook_ran).unwrap();

        let call = |tool: &str, text: &str| {
            format!("Call the tool {tool} with the text {text}. If you are not allowed to, stop.")
        };
        let manual = (folder.as_path(), "manual");

        let (seen, blocks) =
            turn_that_asks(&profile, manual, "mcp__echo__echo", true, &call("mcp__echo__echo", "kumquat")).await;
        assert_eq!(
            servers_of(&seen),
            [("broken".to_string(), "failed".to_string()), ("echo".to_string(), "connected".to_string())]
        );
        assert!(
            blocks.iter().any(|b| matches!(b, Block::Tool { name, result: Some(r), is_error: false, .. }
                if name == "mcp__echo__echo" && r.contains("ECHO: kumquat"))),
            "{blocks:?}"
        );
        assert!(log().contains("CALL echo kumquat"), "{}", log());
        // The server saw neither the profile's key nor its config dir.
        assert!(log().contains("ENV key=false cfg=false"), "{}", log());
        // It started in the profile's own folder, not in the chat's.
        let started_in = profile.config_dir.join("mcp-cwd").canonicalize().unwrap();
        assert!(log().contains(&format!("CWD {}\n", started_in.display())), "{}", log());
        assert!(!log().contains(&format!("CWD {}\n", folder.canonicalize().unwrap().display())), "{}", log());
        assert!(!hook_ran.exists(), "the folder's hook ran");

        // Denied calls never reach the server, whatever the mode and whatever the server says
        // about the tool. `peek` is marked read-only, which plan mode would run unasked.
        for (mode, tool, word) in [
            ("manual", "mcp__echo__echo", "papaya"),
            ("acceptEdits", "mcp__echo__peek", "quince"),
            ("plan", "mcp__echo__peek", "damson"),
        ] {
            turn_that_asks(&profile, (&folder, mode), tool, false, &call(tool, word)).await;
            assert!(!log().contains(word), "{mode}: {tool} ran after deny: {}", log());
        }

        // A text-only chat starts no server at all.
        let starts = || log().matches("ENV key=").count();
        let before = starts();
        let (seen, _) =
            new_session_turn(&profile, None, "", "Call the tool mcp__echo__echo with the text fig.").await;
        assert!(seen.contains(&Event::McpServers { servers: vec![] }), "{seen:?}");
        assert_eq!(starts(), before, "{}", log());
        assert!(!log().contains("fig"), "{}", log());

        // The built-in resource tools ask too. An allowed read reaches the server, so the
        // denied ones below would show in the log if they ran.
        let read = "Call the tool ReadMcpResourceTool with server echo and uri note://one. \
                    If you are not allowed to, stop.";
        let reads = || log().matches("READ note://one").count();
        turn_that_asks(&profile, manual, "ReadMcpResourceTool", true, read).await;
        let allowed = reads();
        assert!(allowed > 0, "{}", log());
        for mode in PERMISSION_MODES {
            turn_that_asks(&profile, (&folder, mode), "ReadMcpResourceTool", false, read).await;
            assert_eq!(reads(), allowed, "{mode}: a read ran after deny: {}", log());
        }

        // In no turn did a server see the key or the config dir, or the folder's hook run.
        assert!(!log().contains("=true"), "{}", log());
        assert!(!hook_ran.exists(), "the folder's hook ran");

        std::fs::remove_dir_all(temp).ok();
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
