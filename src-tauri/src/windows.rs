//! One window per profile. A window's label is the only place its profile comes from.

use crate::db;
use crate::db::models::Profile;
use crate::error::{AppError, Result};
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

const PREFIX: &str = "profile-";

pub fn label(profile_id: &str) -> String {
    format!("{PREFIX}{profile_id}")
}

/// The profile a window shows. Any other label is an error: there is no profile to fall back to.
pub fn profile_of(label: &str) -> Result<String> {
    match label.strip_prefix(PREFIX) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err(AppError {
            message: "This window does not belong to a profile".to_string(),
        }),
    }
}

/// Opens the profile's window, or brings the one it already has to the front.
pub async fn open<R: Runtime>(
    app: &AppHandle<R>,
    pool: &SqlitePool,
    profile: &Profile,
) -> Result<()> {
    db::touch_profile(pool, &profile.id).await?;
    let label = label(&profile.id);
    if let Some(window) = app.get_webview_window(&label) {
        window.unminimize()?;
        window.set_focus()?;
    } else {
        WebviewWindowBuilder::new(app, label, WebviewUrl::default())
            .inner_size(800.0, 600.0)
            .build()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn temp_pool() -> (SqlitePool, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("claude-lite-test-{}.db", uuid::Uuid::new_v4()));
        (db::init_db(path.clone()).await.unwrap(), path)
    }

    #[tokio::test]
    async fn two_windows_with_two_profiles_each_resolve_their_own() {
        let (pool, path) = temp_pool().await;
        let app = tauri::test::mock_app();
        let home = db::list_profiles(&pool).await.unwrap().remove(0);
        let work = db::create_profile(&pool, "Work", "api_key").await.unwrap();

        for profile in [&home, &work] {
            open(app.handle(), &pool, profile).await.unwrap();
            let window = app.get_webview_window(&label(&profile.id)).unwrap();
            assert_eq!(profile_of(window.label()).unwrap(), profile.id);
        }
        assert_eq!(app.webview_windows().len(), 2);

        pool.close().await;
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn a_window_that_is_not_a_profile_window_has_no_profile() {
        assert_eq!(profile_of("profile-3f2a").unwrap(), "3f2a");
        assert_eq!(profile_of("profile-a-b").unwrap(), "a-b");
        for label in ["profile-", "profile", "main", "", "Profile-a", "xprofile-a"] {
            assert!(profile_of(label).is_err(), "{label}");
        }
    }

    #[tokio::test]
    async fn opening_an_open_profile_gives_its_existing_window() {
        let (pool, path) = temp_pool().await;
        let app = tauri::test::mock_app();
        let home = db::list_profiles(&pool).await.unwrap().remove(0);

        open(app.handle(), &pool, &home).await.unwrap();
        // A second build of one label is an error in the mock runtime.
        assert!(open(app.handle(), &pool, &home).await.is_ok());
        assert_eq!(app.webview_windows().len(), 1);

        pool.close().await;
        std::fs::remove_file(path).ok();
    }
}
