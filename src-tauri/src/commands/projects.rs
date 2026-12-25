use crate::db;
use crate::db::models::{Project, ProjectSettings};
use crate::error::{AppError, Result};
use crate::state::AppState;
use crate::windows;
use std::path::Path;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// Refuses a folder that holds the app's own data, or sits inside it. A chat's tools read their
/// folder without asking and, in "Accept edits", write to it: the profiles' MCP configs, which
/// the next turn would run, would be among those files. Paths are compared canonical, so a
/// link to such a folder is refused too.
pub fn check_folder(folder: &Path, data_dir: &Path) -> Result<()> {
    // A folder that is not there yet has no links to follow. A turn checks again.
    let canonical = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let (real_folder, real_data_dir) = (canonical(folder), canonical(data_dir));
    if real_data_dir.starts_with(&real_folder) || real_folder.starts_with(&real_data_dir) {
        return Err(AppError {
            message: format!(
                "Tools cannot work in {}: it contains, or is inside, claude-lite's own data ({}). \
                 They could read and change the profiles' MCP servers without asking.",
                folder.display(),
                data_dir.display()
            ),
        });
    }
    Ok(())
}

/// Refuses a project of another profile than the window's: the id comes from the page.
pub(super) async fn own_project(state: &AppState, window_label: &str, project_id: &str) -> Result<()> {
    let own = windows::profile_of(window_label)?;
    if db::project_profile_id(&state.db, project_id).await? != own {
        return Err(AppError {
            message: "This project belongs to another profile".to_string(),
        });
    }
    Ok(())
}

#[tauri::command]
pub async fn list_projects(
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<Vec<Project>> {
    let profile_id = windows::profile_of(window.label())?;
    let projects = db::list_projects(&state.db, &profile_id).await?;
    Ok(projects)
}

#[tauri::command]
pub async fn create_project(
    window: WebviewWindow,
    state: State<'_, AppState>,
    name: String,
) -> Result<Project> {
    let profile_id = windows::profile_of(window.label())?;
    let project = db::create_project(&state.db, &profile_id, name).await?;
    Ok(project)
}

#[tauri::command]
pub async fn get_project(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Project> {
    own_project(&state, window.label(), &project_id).await?;
    let project = db::get_project(&state.db, &project_id).await?;
    Ok(project)
}

#[tauri::command]
pub async fn get_project_settings(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<ProjectSettings> {
    own_project(&state, window.label(), &project_id).await?;
    let project = db::get_project(&state.db, &project_id).await?;
    let settings: ProjectSettings = serde_json::from_str(&project.settings_json)?;
    Ok(settings)
}

#[tauri::command]
pub async fn update_project_settings(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: String,
    settings: ProjectSettings,
) -> Result<()> {
    own_project(&state, window.label(), &project_id).await?;
    if let Some(folder) = &settings.folder {
        check_folder(Path::new(folder), state.data_dir())?;
    }
    db::update_project_settings(&state.db, &project_id, settings).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_project(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<()> {
    delete_own_project(&state, window.label(), &project_id).await
}

/// Deletes the window's own project. One that is already gone is deleted too: that is a second
/// click on the button, or a list that is behind, and the list drops its row on success.
async fn delete_own_project(state: &AppState, window_label: &str, project_id: &str) -> Result<()> {
    match own_project(state, window_label, project_id).await {
        Err(e) if e.message == db::PROJECT_DELETED => return Ok(()),
        owned => owned?,
    }
    db::delete_project(&state.db, project_id).await?;
    Ok(())
}

/// Let the user pick the folder the project's chats work in. Returns None when they cancel.
/// Only chats created afterwards use it: a chat keeps the folder it started in, because the CLI
/// stores its session per working directory.
#[tauri::command]
pub async fn pick_project_folder(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: String,
) -> Result<Option<Project>> {
    own_project(&state, window.label(), &project_id).await?;
    let Some(folder) = app.dialog().file().blocking_pick_folder() else {
        return Ok(None);
    };
    let project = db::get_project(&state.db, &project_id).await?;
    let mut settings: ProjectSettings = serde_json::from_str(&project.settings_json)?;
    let folder = folder.into_path().map_err(|e| AppError { message: e.to_string() })?;
    check_folder(&folder, state.data_dir())?;
    settings.folder = Some(folder.to_string_lossy().into_owned());
    db::update_project_settings(&state.db, &project_id, settings).await?;
    Ok(Some(db::get_project(&state.db, &project_id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_project_is_reached_only_from_its_own_profiles_window() {
        let (state, _temp) = crate::testing::state().await;
        let home = db::list_profiles(&state.db).await.unwrap().remove(0).id;
        let work = db::create_profile(&state.db, "Work", "subscription").await.unwrap().id;
        let project = db::create_project(&state.db, &work, "P".to_string()).await.unwrap().id;

        own_project(&state, &windows::label(&work), &project).await.unwrap();

        let message = own_project(&state, &windows::label(&home), &project).await.unwrap_err().message;
        assert_eq!(message, "This project belongs to another profile");
        let message = own_project(&state, "main", &project).await.unwrap_err().message;
        assert_eq!(message, "This window does not belong to a profile");
        assert!(own_project(&state, &windows::label(&work), "nope").await.is_err());
    }

    #[tokio::test]
    async fn a_project_that_is_already_gone_is_deleted() {
        let (state, _temp) = crate::testing::state().await;
        let home = db::list_profiles(&state.db).await.unwrap().remove(0).id;
        let work = db::create_profile(&state.db, "Work", "subscription").await.unwrap().id;
        let project = db::create_project(&state.db, &work, "P".to_string()).await.unwrap().id;
        let (home_window, work_window) = (windows::label(&home), windows::label(&work));

        // Not from another profile's window, nor from one without a profile.
        let message = delete_own_project(&state, &home_window, &project).await.unwrap_err().message;
        assert_eq!(message, "This project belongs to another profile");
        assert!(delete_own_project(&state, "main", &project).await.is_err());
        assert_eq!(db::list_projects(&state.db, &work).await.unwrap().len(), 1);

        delete_own_project(&state, &work_window, &project).await.unwrap();
        assert!(db::list_projects(&state.db, &work).await.unwrap().is_empty());
        // A second click on the button, or a list that is behind.
        delete_own_project(&state, &work_window, &project).await.unwrap();
        // Still not from a window without a profile.
        let message = delete_own_project(&state, "main", &project).await.unwrap_err().message;
        assert_eq!(message, "This window does not belong to a profile");
    }

    #[test]
    fn a_folder_that_holds_the_app_data_or_sits_in_it_is_refused() {
        let temp = crate::testing::Temp::new();
        let home = temp.join("home");
        let data_dir = home.join("Library/Application Support/claude-lite");
        std::fs::create_dir_all(data_dir.join("profiles/p1")).unwrap();
        std::fs::create_dir_all(home.join("work/app")).unwrap();
        // The app data dir by another name: the check sees through it.
        std::fs::create_dir_all(home.join("Library/Application Support/claude-lite-dev")).unwrap();

        for folder in ["", "Library", "Library/Application Support/claude-lite", "Library/Application Support/claude-lite/profiles/p1"] {
            let message = check_folder(&home.join(folder), &data_dir).expect_err(folder).message;
            assert!(message.contains("claude-lite's own data"), "{message}");
        }
        for folder in ["work", "work/app", "Library/Application Support/claude-lite-dev", "work/not-there-yet"] {
            check_folder(&home.join(folder), &data_dir).expect(folder);
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&home, home.join("work/link")).unwrap();
            check_folder(&home.join("work/link"), &data_dir).expect_err("a link to the home folder");
            // A data dir reached through a link is the same data dir.
            std::os::unix::fs::symlink(&data_dir, temp.join("data")).unwrap();
            check_folder(&home, &temp.join("data")).expect_err("the data dir behind a link");
        }
    }
}
