use crate::db;
use crate::db::models::{Project, ProjectSettings};
use crate::error::{AppError, Result};
use crate::state::AppState;
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

#[tauri::command]
pub async fn list_projects(state: State<'_, AppState>) -> Result<Vec<Project>> {
    let projects = db::list_projects(&state.db, &state.active()).await?;
    Ok(projects)
}

#[tauri::command]
pub async fn create_project(state: State<'_, AppState>, name: String) -> Result<Project> {
    let project = db::create_project(&state.db, &state.active(), name).await?;
    Ok(project)
}

#[tauri::command]
pub async fn get_project(state: State<'_, AppState>, project_id: String) -> Result<Project> {
    let project = db::get_project(&state.db, &project_id).await?;
    Ok(project)
}

#[tauri::command]
pub async fn get_project_settings(
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectSettings> {
    let project = db::get_project(&state.db, &project_id).await?;
    let settings: ProjectSettings = serde_json::from_str(&project.settings_json)?;
    Ok(settings)
}

#[tauri::command]
pub async fn update_project_settings(
    state: State<'_, AppState>,
    project_id: String,
    settings: ProjectSettings,
) -> Result<()> {
    db::update_project_settings(&state.db, &project_id, settings).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_project(state: State<'_, AppState>, project_id: String) -> Result<()> {
    db::delete_project(&state.db, &project_id).await?;
    Ok(())
}

/// Let the user pick the folder the project's chats work in. Returns None when they cancel.
/// Only chats created afterwards use it: a chat keeps the folder it started in, because the CLI
/// stores its session per working directory.
#[tauri::command]
pub async fn pick_project_folder(
    app: AppHandle,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<Project>> {
    let Some(folder) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let project = db::get_project(&state.db, &project_id).await?;
    let mut settings: ProjectSettings = serde_json::from_str(&project.settings_json)?;
    let folder = folder.into_path().map_err(|e| AppError { message: e.to_string() })?;
    settings.folder = Some(folder.to_string_lossy().into_owned());
    db::update_project_settings(&state.db, &project_id, settings).await?;
    Ok(Some(db::get_project(&state.db, &project_id).await?))
}
