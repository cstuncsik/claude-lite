//! One window per profile. A window's label is the only place its profile comes from.

use crate::db;
use crate::db::models::Profile;
use crate::error::{AppError, Result};
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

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

/// Closes the window of a profile that is about to be deleted. The app quits with its last
/// window, so when this is the only one, `takeover`'s window opens first.
pub async fn close<R: Runtime>(
    app: &AppHandle<R>,
    pool: &SqlitePool,
    profile_id: &str,
    takeover: &Profile,
) -> Result<()> {
    let Some(window) = app.get_webview_window(&label(profile_id)) else {
        return Ok(());
    };
    if app.webview_windows().len() == 1 {
        open(app, pool, takeover).await?;
    }
    // Not close(): a close-requested listener can cancel that.
    Ok(window.destroy()?)
}

/// Shows an error that has no window to appear in, as a dialog and on stderr. With `exit` the
/// app quits when the dialog is dismissed, unless a window has opened by then.
pub fn report(app: &AppHandle, message: &str, exit: bool) {
    eprintln!("{message}");
    let handle = app.clone();
    app.dialog().message(message).kind(MessageDialogKind::Error).show(move |_| {
        if exit && handle.webview_windows().is_empty() {
            handle.exit(1);
        }
    });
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

    /// A mock app and three profiles: the one to close, a bystander and the takeover.
    async fn three_profiles() -> (tauri::App<tauri::test::MockRuntime>, SqlitePool, std::path::PathBuf, [Profile; 3]) {
        let (pool, path) = temp_pool().await;
        let a = db::list_profiles(&pool).await.unwrap().remove(0);
        let b = db::create_profile(&pool, "B", "subscription").await.unwrap();
        let c = db::create_profile(&pool, "C", "subscription").await.unwrap();
        (tauri::test::mock_app(), pool, path, [a, b, c])
    }

    // The mock runtime keeps a destroyed window in `webview_windows()`, so the destroy itself
    // and the open-before-destroy order are only seen in the running app.
    #[tokio::test]
    async fn closing_the_only_window_opens_the_takeover_profile() {
        let (app, pool, path, [a, _, c]) = three_profiles().await;
        open(app.handle(), &pool, &a).await.unwrap();

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.get_webview_window(&label(&c.id)).is_some());
        pool.close().await;
        std::fs::remove_file(path).ok();
    }

    #[tokio::test]
    async fn closing_one_of_two_windows_opens_no_other() {
        let (app, pool, path, [a, b, c]) = three_profiles().await;
        open(app.handle(), &pool, &a).await.unwrap();
        open(app.handle(), &pool, &b).await.unwrap();

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.get_webview_window(&label(&c.id)).is_none());
        pool.close().await;
        std::fs::remove_file(path).ok();
    }

    #[tokio::test]
    async fn closing_a_profile_without_a_window_opens_nothing() {
        let (app, pool, path, [a, _, c]) = three_profiles().await;

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.webview_windows().is_empty());
        pool.close().await;
        std::fs::remove_file(path).ok();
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
