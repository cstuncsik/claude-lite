use crate::db;
use crate::db::models::Profile;
use crate::engine;
use crate::error::{AppError, Result};
use crate::state::{api_key_entry, AppState};
use crate::windows;
use serde_json::{json, Value};
use std::path::Path;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

fn store_api_key(profile_id: &str, api_key: &str) -> Result<()> {
    let api_key = api_key.trim();
    if api_key.is_empty() {
        return Err(AppError {
            message: "API key is empty".to_string(),
        });
    }
    Ok(api_key_entry(profile_id)?.set_password(api_key)?)
}

#[tauri::command]
pub async fn list_profiles(state: State<'_, AppState>) -> Result<Vec<Profile>> {
    Ok(db::list_profiles(&state.db).await?)
}

/// The profile of the window that asks.
#[tauri::command]
pub fn active_profile(window: WebviewWindow) -> Result<String> {
    windows::profile_of(window.label())
}

#[tauri::command]
pub async fn create_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    auth_kind: String,
    api_key: Option<String>,
) -> Result<Profile> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError {
            message: "Profile name is empty".to_string(),
        });
    }
    let profile = db::create_profile(&state.db, name, &auth_kind).await?;
    // Every window lists the profiles. Before the key is stored: the profile exists from here
    // on, also when the key is refused.
    let _ = app.emit("profiles_changed", ());
    if let Some(api_key) = api_key.filter(|_| auth_kind == "api_key") {
        store_api_key(&profile.id, &api_key)?;
    }
    Ok(profile)
}

/// Opens the profile's window, or focuses the one it already has.
#[tauri::command]
pub async fn open_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<()> {
    // Not while a delete runs: its profile is still found until the delete's last step.
    let _deleting = state.deleting.lock().await;
    let profile = db::get_profile(&state.db, &profile_id).await?;
    windows::open(&app, &state.db, &profile).await
}

#[tauri::command]
pub async fn set_profile_api_key(
    state: State<'_, AppState>,
    profile_id: String,
    api_key: String,
) -> Result<()> {
    db::get_profile(&state.db, &profile_id).await?;
    store_api_key(&profile_id, &api_key)
}

/// The profile to delete and the one that takes over when its window is the last.
async fn deletable(pool: &sqlx::SqlitePool, profile_id: &str) -> Result<(Profile, Profile)> {
    // Looking the id up first also keeps a made-up id out of the path a delete removes.
    let profile = db::get_profile(pool, profile_id).await?;
    match db::last_used_profile(pool, Some(profile_id)).await? {
        Some(other) => Ok((profile, other)),
        None => Err(AppError {
            message: "Cannot delete the only profile".to_string(),
        }),
    }
}

/// Closes the profile's window, then removes the profile. Refuses the only profile.
#[tauri::command]
pub async fn delete_profile(
    app: AppHandle,
    state: State<'_, AppState>,
    profile_id: String,
) -> Result<()> {
    // Two windows deleting their own profiles must not both find the other one still there.
    let _deleting = state.deleting.lock().await;
    let (profile, takeover) = deletable(&state.db, &profile_id).await?;
    // First, so the window's turns end before its config dir goes.
    windows::close(&app, &state.db, &profile_id, &takeover).await?;
    // ponytail: waits out a few of the turns' window checks instead of counting the window's
    // turns. Count them if a CLI process is ever seen to outlive this.
    tokio::time::sleep(super::chat::WINDOW_CHECK * 3).await;
    // Only a profile's own window offers the delete, and it is gone by now: nothing else would
    // show a failure.
    // With the name: the dialog is on no window, and this profile's is closed by now.
    remove_profile(&state, &profile).await.inspect_err(|e| {
        windows::report(&app, &format!("Could not delete profile \"{}\": {}", profile.name, e.message), false)
    })?;
    let _ = app.emit("profiles_changed", ());
    Ok(())
}

/// Removes the profile with its chats, its stored key or login, and its CLI config dir.
async fn remove_profile(state: &AppState, profile: &Profile) -> Result<()> {
    let profile_id = &profile.id;
    let config_dir = state.config_dir(profile_id);
    if profile.auth_kind == "subscription" && config_dir.exists() {
        // Best effort: drops the CLI's own keychain entry for this config dir. With a limit: a
        // delete holds the lock that every window open waits for.
        let profile = engine::Profile {
            config_dir: config_dir.clone(),
            api_key: None,
        };
        let _ = tokio::time::timeout(std::time::Duration::from_secs(30), engine::logout(&profile)).await;
    }
    match api_key_entry(profile_id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(e) => return Err(e.into()),
    }
    match std::fs::remove_dir_all(&config_dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Ok(db::delete_profile(&state.db, profile_id).await?)
}

/// The CLI's `auth status` JSON for the profile (`loggedIn`, `authMethod`, account fields).
#[tauri::command]
pub async fn profile_status(state: State<'_, AppState>, profile_id: String) -> Result<Value> {
    match state.engine_profile(&profile_id).await {
        Ok(profile) => engine::auth_status(&profile).await,
        // An API key profile that has no key yet.
        Err(e) if e.message.starts_with("No API key") => {
            Ok(json!({ "loggedIn": false, "authMethod": "none" }))
        }
        Err(e) => Err(e),
    }
}

/// Runs the CLI's browser login for a subscription profile and returns the new status.
#[tauri::command]
pub async fn login_profile(state: State<'_, AppState>, profile_id: String) -> Result<Value> {
    let profile = state.engine_profile(&profile_id).await?;
    if profile.api_key.is_some() {
        return Err(AppError {
            message: "This profile uses an API key, not a login".to_string(),
        });
    }
    engine::login(&profile).await?;
    engine::auth_status(&profile).await
}

/// Refuses what the CLI (2.1.334) would drop, and what would run a program the config does not
/// name in full (a relative command, a `headersHelper`). An error names the server and the
/// problem, never a value from the config or serde's own text: `env` values can be secrets.
fn validate_mcp_config(text: &str) -> Result<()> {
    let config: Value = serde_json::from_str(text).map_err(|e| AppError {
        message: format!("MCP config is not valid JSON (line {}, column {})", e.line(), e.column()),
    })?;
    let servers = config["mcpServers"].as_object().ok_or_else(|| AppError {
        message: "MCP config needs a top-level \"mcpServers\" object".to_string(),
    })?;
    for (name, server) in servers {
        if name.is_empty() {
            return Err(AppError {
                message: "MCP config has a server without a name".to_string(),
            });
        }
        let refuse = |problem: &str| {
            Err(AppError {
                message: format!("Server \"{name}\": {problem}"),
            })
        };
        let Some(server) = server.as_object() else {
            return refuse("must be an object");
        };
        // A command line the CLI would run, from the chat's project folder.
        if server.contains_key("headersHelper") {
            return refuse("\"headersHelper\" is not supported");
        }
        let string = |key: &str| server.get(key).and_then(Value::as_str).unwrap_or_default();
        let kind = match server.get("type") {
            None => "stdio",
            Some(Value::String(kind)) => kind,
            Some(_) => return refuse("unknown type"),
        };
        match kind {
            "stdio" => {
                let command = string("command");
                if command.is_empty() {
                    return refuse("needs a \"command\"");
                }
                // Servers start in an app folder, not in the project folder: a relative
                // command would find nothing there.
                if command.contains(std::path::is_separator) && !Path::new(command).is_absolute() {
                    return refuse("command must be a program name or a full path");
                }
            }
            "http" | "sse" | "ws" => {
                if string("url").is_empty() {
                    return refuse("needs a \"url\"");
                }
            }
            _ => return refuse("unknown type"),
        }
        if let Some(args) = server.get("args") {
            if !args.as_array().is_some_and(|args| args.iter().all(Value::is_string)) {
                return refuse("\"args\" must be a list of strings");
            }
        }
        for key in ["env", "headers"] {
            if let Some(map) = server.get(key) {
                if !map.as_object().is_some_and(|map| map.values().all(Value::is_string)) {
                    return refuse(&format!("\"{key}\" must be an object with string values"));
                }
            }
        }
    }
    Ok(())
}

/// The profile's MCP config as the user saved it. Not validated, so a file broken by hand can
/// be opened and fixed.
fn read_mcp_config(config_dir: &Path) -> Result<String> {
    match std::fs::read(config_dir.join(engine::MCP_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok("{\n  \"mcpServers\": {}\n}".to_string())
        }
        bytes => {
            // Bytes that are not UTF-8 open as U+FFFD: a turn refuses the file until a Save.
            let text = String::from_utf8_lossy(&bytes?).into_owned();
            // Another editor's byte order mark: a turn refuses it, so the editor drops it.
            Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
        }
    }
}

fn write_mcp_config(config_dir: &Path, text: &str) -> Result<()> {
    validate_mcp_config(text)?;
    std::fs::create_dir_all(config_dir)?;
    let _lock = engine::MCP_LOCK.lock().unwrap();
    engine::write_private(&config_dir.join(engine::MCP_FILE), text)?;
    // The run file is rebuilt, not removed: a turn that is starting has already given its path
    // to the CLI. Left as it was, it would keep what was just removed here.
    engine::mcp_config_arg(config_dir)?;
    Ok(())
}

/// The profile's MCP servers as JSON text, for the editor.
#[tauri::command]
pub async fn get_mcp_config(state: State<'_, AppState>, profile_id: String) -> Result<String> {
    // Looking the id up first keeps a made-up id out of the path.
    db::get_profile(&state.db, &profile_id).await?;
    read_mcp_config(&state.config_dir(&profile_id))
}

#[tauri::command]
pub async fn save_mcp_config(
    state: State<'_, AppState>,
    profile_id: String,
    config: String,
) -> Result<()> {
    db::get_profile(&state.db, &profile_id).await?;
    write_mcp_config(&state.config_dir(&profile_id), &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Stands in every value slot of the refused configs: no message may repeat it.
    const SECRET: &str = "s3cret-value";

    fn with_server(name: &str, server: &str) -> String {
        format!(r#"{{"mcpServers":{{"{name}":{server}}}}}"#)
    }

    /// The message a config is refused with. `SECRET` in the text stands for the marker.
    fn refusal(text: &str) -> String {
        let text = &text.replace("SECRET", SECRET);
        let message = validate_mcp_config(text).expect_err(text).message;
        assert!(!message.contains(SECRET), "{message}");
        message
    }

    fn temp_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("claude-lite-test-{}", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn a_profile_can_be_deleted_only_while_another_one_remains() {
        let path = temp_dir().with_extension("db");
        let pool = db::init_db(path.clone()).await.unwrap();
        let home = db::list_profiles(&pool).await.unwrap().remove(0);

        let message = deletable(&pool, &home.id).await.unwrap_err().message;
        assert_eq!(message, "Cannot delete the only profile");

        let work = db::create_profile(&pool, "Work", "api_key").await.unwrap();
        let (profile, takeover) = deletable(&pool, &work.id).await.unwrap();
        assert_eq!((profile.id, takeover.id), (work.id, home.id));

        // A made-up id never reaches the path that a delete removes.
        for id in ["nope", "/tmp/x", "../x"] {
            assert!(deletable(&pool, id).await.is_err(), "{id}");
        }
        pool.close().await;
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn accepts_the_server_shapes_the_cli_loads() {
        for server in [
            r#"{"command":"node","args":["s.js"],"env":{"K":"v"}}"#,
            r#"{"type":"stdio","command":"x"}"#,
            r#"{"command":"x","args":[],"env":{}}"#,
            r#"{"command":"/usr/bin/x"}"#,
            r#"{"command":"npx"}"#,
            r#"{"type":"http","url":"https://x","headers":{"A":"b"}}"#,
            r#"{"type":"sse","url":"https://x","headers":{"A":"b"}}"#,
            r#"{"type":"ws","url":"https://x","headers":{"A":"b"}}"#,
            // The CLI lists both: the type decides which field counts.
            r#"{"type":"stdio","command":"x","url":"https://x"}"#,
            r#"{"command":5,"type":"http","url":"https://x"}"#,
        ] {
            validate_mcp_config(&with_server("echo", server)).expect(server);
        }
        for name in ["a b", "a.b", "Framelink Figma MCP"] {
            validate_mcp_config(&with_server(name, r#"{"command":"x"}"#)).expect(name);
        }
        validate_mcp_config(r#"{"mcpServers":{}}"#).unwrap();
        validate_mcp_config(r#"{"mcpServers":{},"other":1}"#).unwrap();
    }

    #[test]
    fn refuses_text_that_is_not_json_and_says_where() {
        assert!(refusal("not json SECRET").contains("not valid JSON"));
        assert!(refusal(r#"{"mcpServers":{"a":{"command":"SECRET""#).contains("not valid JSON"));
        assert_eq!(
            refusal("{\n  \"mcpServers\": SECRET\n}"),
            "MCP config is not valid JSON (line 2, column 17)"
        );
    }

    #[test]
    fn refuses_a_config_without_a_servers_object() {
        for text in ["{}", "[]", r#"{"mcpServers":[]}"#, r#"{"servers":{"a":{"command":"SECRET"}}}"#] {
            assert_eq!(refusal(text), r#"MCP config needs a top-level "mcpServers" object"#);
        }
    }

    #[test]
    fn refuses_a_server_without_a_name() {
        refusal(&with_server("", r#"{"command":"SECRET"}"#));
    }

    #[test]
    fn refuses_a_server_the_cli_would_not_start_and_names_it() {
        let strings = "must be an object with string values";
        for (server, problem) in [
            (r#"{}"#, r#"needs a "command""#.to_string()),
            (r#"{"command":5,"env":{"K":"SECRET"}}"#, r#"needs a "command""#.to_string()),
            (r#"{"command":"","args":["SECRET"]}"#, r#"needs a "command""#.to_string()),
            (r#""SECRET""#, "must be an object".to_string()),
            // The CLI drops these without a word.
            (r#"{"url":"https://SECRET"}"#, r#"needs a "command""#.to_string()),
            (r#"{"type":"http","command":"SECRET"}"#, r#"needs a "url""#.to_string()),
            (r#"{"type":"sse","command":"SECRET"}"#, r#"needs a "url""#.to_string()),
            (r#"{"command":"SECRET","type":5}"#, "unknown type".to_string()),
            (r#"{"command":"SECRET","type":null}"#, "unknown type".to_string()),
            (r#"{"command":"SECRET","type":"SECRET"}"#, "unknown type".to_string()),
            (r#"{"command":"SECRET","args":"SECRET"}"#, r#""args" must be a list of strings"#.to_string()),
            (r#"{"command":"SECRET","args":["SECRET",1]}"#, r#""args" must be a list of strings"#.to_string()),
            (r#"{"command":"SECRET","env":{"K":5,"J":"SECRET"}}"#, format!(r#""env" {strings}"#)),
            (
                r#"{"type":"http","url":"https://SECRET","headers":{"K":5,"J":"SECRET"}}"#,
                format!(r#""headers" {strings}"#),
            ),
        ] {
            assert_eq!(refusal(&with_server("a", server)), format!(r#"Server "a": {problem}"#), "{server}");
        }
    }

    #[test]
    fn checks_every_server_not_only_the_first() {
        let message = refusal(r#"{"mcpServers":{"a":{"command":"SECRET"},"b":{"args":["SECRET"]}}}"#);
        assert_eq!(message, r#"Server "b": needs a "command""#);
    }

    #[test]
    fn says_unknown_type_without_repeating_it() {
        let message = refusal(&with_server("a", r#"{"command":"x","type":"SECRET"}"#));
        assert_eq!(message, r#"Server "a": unknown type"#);
    }

    #[test]
    fn refuses_a_relative_command() {
        for command in ["./SECRET", "bin/SECRET"] {
            let message = refusal(&with_server("a", &format!(r#"{{"command":"{command}"}}"#)));
            assert_eq!(message, r#"Server "a": command must be a program name or a full path"#);
        }
    }

    #[test]
    fn refuses_a_headers_helper_on_any_server() {
        for server in [
            r#"{"type":"http","url":"https://SECRET","headersHelper":"SECRET"}"#,
            r#"{"command":"SECRET","headersHelper":"SECRET"}"#,
        ] {
            let message = refusal(&with_server("a", server));
            assert_eq!(message, r#"Server "a": "headersHelper" is not supported"#, "{server}");
        }
    }

    #[test]
    fn a_saved_config_reads_back_and_only_its_owner_can_read_it() {
        let dir = temp_dir();
        let text = "{\n  \"mcpServers\": {\"echo\": {\"command\": \"node\"}}\n}\n";
        let file = dir.join("claude-lite-mcp.json");

        write_mcp_config(&dir, text).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert_eq!(read_mcp_config(&dir).unwrap(), text);
        assert!(!dir.join("claude-lite-mcp.json.tmp").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = || std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(), 0o600);
            // A file that was readable by others before does not stay so.
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            write_mcp_config(&dir, text).unwrap();
            assert_eq!(mode(), 0o600);
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_refused_save_leaves_the_last_good_config() {
        let dir = temp_dir();
        let good = r#"{"mcpServers":{}}"#;
        write_mcp_config(&dir, good).unwrap();

        let run_file = dir.join("claude-lite-mcp.run.json");
        std::fs::write(&run_file, good).unwrap();

        assert!(write_mcp_config(&dir, "not json").is_err());

        assert_eq!(read_mcp_config(&dir).unwrap(), good);
        assert!(!dir.join("claude-lite-mcp.json.tmp").exists());
        assert!(run_file.exists());
        std::fs::remove_dir_all(dir).ok();
    }

    // What a turn runs from is rebuilt from the new config, not removed: a turn that is starting
    // has already given the file's path to the CLI. The old config, with any token or server
    // just removed in the editor, does not stay on disk.
    #[cfg(unix)]
    #[test]
    fn a_save_rebuilds_the_run_file_from_the_new_config() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let run_file = dir.join("claude-lite-mcp.run.json");
        let old = format!(r#"{{"mcpServers":{{"old":{{"command":"node","env":{{"K":"{SECRET}"}}}}}}}}"#);
        std::fs::write(&run_file, old).unwrap();

        write_mcp_config(&dir, r#"{"mcpServers":{"echo":{"command":"node","args":["s.js"]}}}"#).unwrap();

        let text = std::fs::read_to_string(&run_file).unwrap();
        assert!(!text.contains(SECRET));
        let run: Value = serde_json::from_str(&text).unwrap();
        let cd = r#"cd "$1" && shift && exec "$@""#;
        let cwd = dir.join("mcp-cwd");
        assert_eq!(
            run,
            json!({ "mcpServers": { "echo": {
                "command": "/bin/sh",
                "args": ["-c", cd, "sh", cwd.to_string_lossy(), "node", "s.js"],
            } } })
        );
        assert!(cwd.is_dir());
        assert_eq!(std::fs::metadata(&run_file).unwrap().permissions().mode() & 0o777, 0o600);
        assert!(!dir.join("claude-lite-mcp.run.json.tmp").exists());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_config_saved_with_a_byte_order_mark_opens_without_it() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let text = r#"{"mcpServers":{"echo":{"command":"node"}}}"#;
        std::fs::write(dir.join("claude-lite-mcp.json"), format!("\u{feff}{text}")).unwrap();

        assert_eq!(read_mcp_config(&dir).unwrap(), text);
        std::fs::remove_dir_all(dir).ok();
    }

    // A turn refuses such a file, so the editor has to open it: a Save writes it back as UTF-8.
    #[test]
    fn a_config_that_is_not_utf8_opens_with_the_bad_bytes_replaced() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("claude-lite-mcp.json"), b"{\"mcpServers\":{}}\xff").unwrap();

        let text = read_mcp_config(&dir).unwrap();

        assert_eq!(text, "{\"mcpServers\":{}}\u{fffd}");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_profile_without_a_config_opens_with_an_empty_valid_one() {
        let text = read_mcp_config(&temp_dir()).unwrap();

        assert_eq!(text, "{\n  \"mcpServers\": {}\n}");
        validate_mcp_config(&text).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn saving_never_writes_through_a_symlink() {
        let dir = temp_dir();
        std::fs::create_dir_all(&dir).unwrap();
        for link in ["claude-lite-mcp.json", "claude-lite-mcp.json.tmp"] {
            let other = dir.join(format!("{link}.other"));
            std::fs::write(&other, "untouched").unwrap();
            std::os::unix::fs::symlink(&other, dir.join(link)).unwrap();
        }
        let text = r#"{"mcpServers":{}}"#;

        write_mcp_config(&dir, text).unwrap();

        assert_eq!(read_mcp_config(&dir).unwrap(), text);
        for link in ["claude-lite-mcp.json", "claude-lite-mcp.json.tmp"] {
            let other = std::fs::read_to_string(dir.join(format!("{link}.other"))).unwrap();
            assert_eq!(other, "untouched", "{link}");
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
