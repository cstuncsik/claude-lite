use crate::db;
use crate::db::models::Profile;
use crate::engine;
use crate::error::{AppError, Result};
use crate::state::{api_key_entry, AppState};
use serde_json::{json, Value};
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
