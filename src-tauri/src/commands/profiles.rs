use crate::db;
use crate::db::models::Profile;
use crate::engine;
use crate::error::{AppError, Result};
use crate::state::{api_key_entry, AppState};
use serde_json::{json, Value};
use std::io::Write;
use std::path::Path;
use tauri::State;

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

#[tauri::command]
pub fn active_profile(state: State<'_, AppState>) -> String {
    state.active()
}

#[tauri::command]
pub async fn create_profile(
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
    if let Some(api_key) = api_key.filter(|_| auth_kind == "api_key") {
        store_api_key(&profile.id, &api_key)?;
    }
    Ok(profile)
}

#[tauri::command]
pub async fn select_profile(state: State<'_, AppState>, profile_id: String) -> Result<()> {
    db::touch_profile(&state.db, &profile_id).await?;
    *state.active.lock().unwrap() = profile_id;
    Ok(())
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

/// Removes the profile with its chats, its stored key or login, and its CLI config dir.
#[tauri::command]
pub async fn delete_profile(state: State<'_, AppState>, profile_id: String) -> Result<()> {
    // Looking the id up first also keeps a made-up id out of the path removed below.
    let profile = db::get_profile(&state.db, &profile_id).await?;
    if state.active() == profile_id {
        return Err(AppError {
            message: "Switch to another profile before deleting this one".to_string(),
        });
    }

    let config_dir = state.profiles_dir.join(&profile_id);
    if profile.auth_kind == "subscription" && config_dir.exists() {
        // Best effort: drops the CLI's own keychain entry for this config dir.
        let _ = engine::logout(&engine::Profile {
            config_dir: config_dir.clone(),
            api_key: None,
        })
        .await;
    }
    match api_key_entry(&profile_id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => {}
        Err(e) => return Err(e.into()),
    }
    match std::fs::remove_dir_all(&config_dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Ok(db::delete_profile(&state.db, &profile_id).await?)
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

/// Refuses what the CLI (2.1.334) would drop or fail on. An error names the server and the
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
                // The CLI starts servers in the chat's project folder, so a relative command
                // would run whatever that project ships.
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
    match std::fs::read_to_string(config_dir.join(engine::MCP_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok("{\n  \"mcpServers\": {}\n}".to_string())
        }
        text => Ok(text?),
    }
}

fn write_mcp_config(config_dir: &Path, text: &str) -> Result<()> {
    validate_mcp_config(text)?;
    std::fs::create_dir_all(config_dir)?;
    let file = config_dir.join(engine::MCP_FILE);
    let temp = config_dir.join(format!("{}.tmp", engine::MCP_FILE));
    match std::fs::remove_file(&temp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    // `create_new` never follows a symlink planted at the temp name, and the rename replaces
    // one at the target instead of writing through it.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    // Server `env` values can be secrets: only the owner may read the file.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temp)?.write_all(text.as_bytes())?;
    Ok(std::fs::rename(&temp, &file)?)
}

/// The profile's MCP servers as JSON text, for the editor.
#[tauri::command]
pub async fn get_mcp_config(state: State<'_, AppState>, profile_id: String) -> Result<String> {
    // Looking the id up first keeps a made-up id out of the path.
    db::get_profile(&state.db, &profile_id).await?;
    read_mcp_config(&state.profiles_dir.join(&profile_id))
}

#[tauri::command]
pub async fn save_mcp_config(
    state: State<'_, AppState>,
    profile_id: String,
    config: String,
) -> Result<()> {
    db::get_profile(&state.db, &profile_id).await?;
    write_mcp_config(&state.profiles_dir.join(&profile_id), &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Stands in every value slot of the refused configs: no message may repeat it.
    const SECRET: &str = "s3cret-value";

    fn with_server(name: &str, server: &str) -> String {
        format!(r#"{{"mcpServers":{{"{name}":{server}}}}}"#)
    }

    fn refusal(text: &str) -> String {
        let message = validate_mcp_config(text).expect_err(text).message;
        assert!(!message.contains(SECRET), "{message}");
        message
    }

    fn temp_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("claude-lite-test-{}", uuid::Uuid::new_v4()))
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
        assert!(refusal("not json s3cret-value").contains("not valid JSON"));
        assert!(refusal(r#"{"mcpServers":{"a":{"command":"s3cret-value""#).contains("not valid JSON"));
        assert_eq!(
            refusal("{\n  \"mcpServers\": s3cret-value\n}"),
            "MCP config is not valid JSON (line 2, column 17)"
        );
    }

    #[test]
    fn refuses_a_config_without_a_servers_object() {
        for text in ["{}", "[]", r#"{"mcpServers":[]}"#, r#"{"servers":{"a":{"command":"s3cret-value"}}}"#] {
            assert_eq!(refusal(text), r#"MCP config needs a top-level "mcpServers" object"#);
        }
    }

    #[test]
    fn refuses_a_server_without_a_name() {
        refusal(&with_server("", r#"{"command":"s3cret-value"}"#));
    }

    #[test]
    fn refuses_a_server_the_cli_would_not_start_and_names_it() {
        for server in [
            r#"{}"#,
            r#"{"command":5,"env":{"K":"s3cret-value"}}"#,
            r#"{"command":"","args":["s3cret-value"]}"#,
            r#""s3cret-value""#,
            // The CLI drops these without a word.
            r#"{"url":"https://s3cret-value"}"#,
            r#"{"type":"http","command":"s3cret-value"}"#,
            r#"{"type":"sse","command":"s3cret-value"}"#,
            r#"{"command":"s3cret-value","type":5}"#,
            r#"{"command":"s3cret-value","type":null}"#,
            r#"{"command":"s3cret-value","type":"s3cret-value"}"#,
            r#"{"command":"s3cret-value","args":"s3cret-value"}"#,
            r#"{"command":"s3cret-value","args":["s3cret-value",1]}"#,
            r#"{"command":"s3cret-value","env":{"K":5,"J":"s3cret-value"}}"#,
            r#"{"type":"http","url":"https://s3cret-value","headers":{"K":5,"J":"s3cret-value"}}"#,
        ] {
            let message = refusal(&with_server("a", server));
            assert!(message.starts_with(r#"Server "a": "#), "{server}: {message}");
        }
    }

    #[test]
    fn says_unknown_type_without_repeating_it() {
        let message = refusal(&with_server("a", r#"{"command":"x","type":"s3cret-value"}"#));
        assert_eq!(message, r#"Server "a": unknown type"#);
    }

    #[test]
    fn refuses_a_command_relative_to_the_project_folder() {
        for command in ["./s3cret-value", "bin/s3cret-value"] {
            let message = refusal(&with_server("a", &format!(r#"{{"command":"{command}"}}"#)));
            assert_eq!(message, r#"Server "a": command must be a program name or a full path"#);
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

        assert!(write_mcp_config(&dir, "not json").is_err());

        assert_eq!(read_mcp_config(&dir).unwrap(), good);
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
