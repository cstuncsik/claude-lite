//! One window per profile. A window's label is the only place its profile comes from.

use crate::db;
use crate::db::models::Profile;
use crate::error::{AppError, Result};
use crate::state::AppState;
use sqlx::SqlitePool;
use tauri::{AppHandle, Manager, Runtime, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

// Also in capabilities/default.json ("profile-*"): a window outside it may not listen to events.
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

fn title(profile_name: &str) -> String {
    format!("{profile_name} - claude-lite")
}

/// Whether a window may load the page: only the app's own. `dev_url` is where the dev server
/// serves it.
fn is_app_url(url: &Url, dev_url: Option<&Url>) -> bool {
    // The built app is served under the first name on macOS and Linux and under the second on
    // Windows. Where an OS does not serve it, the name is whatever answers on this machine, as
    // it is with a port anywhere.
    let built = url.port().is_none()
        && match (url.scheme(), url.host_str()) {
            ("tauri", Some("localhost")) => !cfg!(windows),
            ("http", Some("tauri.localhost")) => cfg!(windows),
            _ => false,
        };
    let served = built || dev_url.is_some_and(|dev_url| url.origin() == dev_url.origin());
    // The app is one page. Another path is a relative link in an answer.
    served && matches!(url.path(), "" | "/" | "/index.html")
}

/// Whether the window loads the page. A web link in an answer goes to `browser`: followed
/// here, its page would take the app's place in the window.
fn navigate(url: &Url, dev_url: Option<&Url>, browser: impl FnOnce(&Url)) -> bool {
    if is_app_url(url, dev_url) {
        return true;
    }
    if matches!(url.scheme(), "http" | "https") {
        browser(url);
    }
    false
}

/// How far a new window opens from the one before it, down and to the right.
const STEP: f64 = 28.0;

/// A place for a new window: a step from `front`, and on from there while a window is already
/// at that place.
// ponytail: after enough windows this runs off the screen. Wrap around if anyone opens that many.
fn free_place(front: (f64, f64), taken: &[(f64, f64)]) -> (f64, f64) {
    let mut place = (front.0 + STEP, front.1 + STEP);
    while taken.iter().any(|at| (at.0 - place.0).abs() < 1.0 && (at.1 - place.1).abs() < 1.0) {
        place = (place.0 + STEP, place.1 + STEP);
    }
    place
}

/// Where the next window opens, so it is not exactly on top of another. None for the first one.
fn next_place<R: Runtime>(app: &AppHandle<R>) -> Option<(f64, f64)> {
    let place = |window: &WebviewWindow<R>| {
        let at = window.outer_position().ok()?.to_logical::<f64>(window.scale_factor().ok()?);
        Some((at.x, at.y))
    };
    let windows: Vec<_> = app.webview_windows().into_values().collect();
    let front = windows.iter().find(|window| window.is_focused().unwrap_or(false)).or(windows.first())?;
    let taken: Vec<_> = windows.iter().filter_map(place).collect();
    Some(free_place(place(front)?, &taken))
}

/// Opens the profile's window, or brings the one it already has to the front. The caller holds
/// `AppState::deleting`, so the profile is not on its way out.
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
        let handle = app.clone();
        let dev_url = app.config().build.dev_url.clone().filter(|_| tauri::is_dev());
        let mut window = WebviewWindowBuilder::new(app, label, WebviewUrl::default())
            .title(title(&profile.name))
            .inner_size(800.0, 600.0)
            .on_navigation(move |url| {
                navigate(url, dev_url.as_ref(), |url| {
                    let _ = handle.opener().open_url(url.as_str(), None::<&str>);
                })
            });
        if let Some((x, y)) = next_place(app) {
            window = window.position(x, y);
        }
        window.build()?;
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

/// Shows an error that no open window asked for, as a dialog and on stderr. With `exit` the app
/// quits when the dialog is dismissed, unless a window has opened by then.
pub fn report<R: Runtime>(app: &AppHandle<R>, message: &str, exit: bool) {
    eprintln!("{message}");
    let handle = app.clone();
    // On no window: on macOS the alert is then a system one, seen in front of whatever app is in
    // front, so no window has to come forward for it. It stays up if the app quits first.
    app.dialog().message(message).kind(MessageDialogKind::Error).show(move |_| {
        if exit && handle.webview_windows().is_empty() {
            // Not `handle.exit(1)`: under `Builder::run` its code is dropped and the app exits 0.
            std::process::exit(1);
        }
    });
}

/// The name given with `--profile <name>` or `--profile=<name>`. The first one counts.
pub fn profile_arg(args: &[String]) -> Result<Option<&str>> {
    for (i, arg) in args.iter().enumerate() {
        if let Some(name) = arg.strip_prefix("--profile=") {
            return Ok(Some(name));
        }
        if arg == "--profile" {
            return match args.get(i + 1) {
                Some(name) => Ok(Some(name)),
                None => Err(AppError {
                    message: "--profile needs a profile name".to_string(),
                }),
            };
        }
    }
    Ok(None)
}

/// The profile a launch asks for: the named one, or without the flag the last used.
pub async fn launch_profile(pool: &SqlitePool, args: &[String]) -> Result<Profile> {
    let Some(name) = profile_arg(args)? else {
        let last_used = db::last_used_profile(pool, None).await?;
        return Ok(last_used.expect("init_db leaves at least one profile"));
    };
    let named = db::list_profiles(pool).await?.into_iter().find(|profile| profile.name == name);
    // Never another profile instead: the user would be working under the wrong account.
    named.ok_or_else(|| AppError {
        message: format!("No profile named \"{name}\""),
    })
}

/// Opens the window a launch asks for, at startup and when a second launch hands over.
pub async fn open_for_args<R: Runtime>(app: &AppHandle<R>, args: &[String]) -> Result<()> {
    // A second launch can arrive before setup has managed the state.
    let state = app.try_state::<AppState>().ok_or_else(|| AppError {
        message: "claude-lite is still starting, try again".to_string(),
    })?;
    // Not while a delete runs: its profile is still found until the delete's last step.
    let _deleting = state.deleting.lock().await;
    let profile = launch_profile(&state.db, args).await?;
    open(app, &state.db, &profile).await
}

/// Opens the window a second launch asks for. The single-instance listener calls this.
pub fn second_launch<R: Runtime>(app: &AppHandle<R>, args: Vec<String>) {
    let app = app.clone();
    // A thread, not a task: the plugin's listener (2.3.6) blocks the runtime worker it calls from,
    // and a task spawned there waits in that worker's own slot until the next launch arrives.
    std::thread::spawn(move || {
        tauri::async_runtime::block_on(async {
            if let Err(e) = open_for_args(&app, &args).await {
                // With what failed: nothing on screen says a launch was tried.
                report(&app, &format!("Could not open the window: {}", e.message), false);
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    /// Where this OS serves the built app, and where another OS does: here that name is
    /// whatever answers on this machine.
    const BUILT: (&str, &str) = if cfg!(windows) {
        ("http://tauri.localhost", "tauri://localhost")
    } else {
        ("tauri://localhost", "http://tauri.localhost")
    };

    #[test]
    fn a_window_loads_only_the_apps_own_page() {
        let (built, elsewhere) = BUILT;
        let dev = url("http://localhost:1420/");
        for own in [built.to_string(), format!("{built}/"), format!("{built}/index.html")] {
            assert!(is_app_url(&url(&own), None), "{own}");
        }
        assert!(is_app_url(&url("http://localhost:1420/"), Some(&dev)));
        for other in [
            format!("{elsewhere}/"),
            format!("{built}:8080/"),
            // A relative link in an answer.
            format!("{built}/README.md"),
            "http://tauri.localhost:8080/".to_string(),
            // Nothing serves the app over https, on Windows either.
            "https://tauri.localhost/".to_string(),
            "https://example.com/".to_string(),
            "http://localhost:1420/".to_string(),
            "tauri://example.com/".to_string(),
            "https://tauri.localhost.example.com/".to_string(),
            "file:///etc/passwd".to_string(),
            "javascript:alert(1)".to_string(),
            "data:text/html,x".to_string(),
        ] {
            assert!(!is_app_url(&url(&other), None), "{other}");
        }
        for other in ["http://localhost:3000/", "https://localhost:1420/", "http://localhost:1420/README.md"] {
            assert!(!is_app_url(&url(other), Some(&dev)), "{other}");
        }
    }

    #[test]
    fn a_link_goes_to_the_browser_and_the_window_stays_on_the_app() {
        let navigated = |to: &str| {
            let mut opened = None;
            let loads = navigate(&url(to), None, |url| opened = Some(url.to_string()));
            (loads, opened)
        };

        assert_eq!(navigated(BUILT.0), (true, None));
        assert_eq!(navigated("https://example.com/a"), (false, Some("https://example.com/a".to_string())));
        assert_eq!(navigated("http://tauri.localhost:8080/"), (false, Some("http://tauri.localhost:8080/".to_string())));
        // Neither loaded nor handed on: only a web link is the browser's.
        assert_eq!(navigated("file:///etc/passwd"), (false, None));
        assert_eq!(navigated("tauri://example.com/"), (false, None));
    }

    #[test]
    fn a_new_window_opens_a_step_from_the_one_in_front_and_on_no_other() {
        assert_eq!(free_place((100.0, 50.0), &[(100.0, 50.0)]), (128.0, 78.0));
        // Two were opened from the same window: the second goes a step further.
        let taken = [(100.0, 50.0), (128.0, 78.0), (156.2, 106.4)];
        assert_eq!(free_place((100.0, 50.0), &taken), (184.0, 134.0));
        // A window that is only near is no reason to move on.
        assert_eq!(free_place((100.0, 50.0), &[(128.0, 90.0)]), (128.0, 78.0));
    }

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    // The mock runtime has no titles, so the window carrying it is only seen in the running app.
    #[test]
    fn the_title_is_the_profile_name_then_the_app_name() {
        assert_eq!(title("Work"), "Work - claude-lite");
    }

    #[test]
    fn the_profile_flag_gives_the_name_that_follows_it() {
        assert_eq!(profile_arg(&args(&["app"])).unwrap(), None);
        assert_eq!(profile_arg(&args(&["app", "--other"])).unwrap(), None);
        assert_eq!(profile_arg(&args(&["app", "--profile", "Work"])).unwrap(), Some("Work"));
        assert_eq!(profile_arg(&args(&["app", "--profile=Work"])).unwrap(), Some("Work"));
        let twice = args(&["app", "--profile", "Work", "--profile=Home"]);
        assert_eq!(profile_arg(&twice).unwrap(), Some("Work"));
    }

    #[test]
    fn profile_without_a_value_is_an_error() {
        let message = profile_arg(&args(&["app", "--profile"])).unwrap_err().message;
        assert_eq!(message, "--profile needs a profile name");
    }

    /// Default and Work, with Default used last although Work is the newer one.
    async fn default_and_work() -> (SqlitePool, Temp, Profile, Profile) {
        let (pool, temp) = temp_pool().await;
        let default = db::list_profiles(&pool).await.unwrap().remove(0);
        let work = db::create_profile(&pool, "Work", "api_key").await.unwrap();
        db::touch_profile(&pool, &default.id).await.unwrap();
        (pool, temp, default, work)
    }

    #[tokio::test]
    async fn without_the_flag_the_last_used_profile_opens() {
        let (pool, _temp, default, _) = default_and_work().await;

        assert_eq!(launch_profile(&pool, &args(&["app"])).await.unwrap().id, default.id);

        pool.close().await;
    }

    #[tokio::test]
    async fn the_profile_flag_opens_the_profile_with_that_name() {
        let (pool, _temp, _, work) = default_and_work().await;

        for flag in [args(&["app", "--profile", "Work"]), args(&["app", "--profile=Work"])] {
            assert_eq!(launch_profile(&pool, &flag).await.unwrap().id, work.id);
        }

        pool.close().await;
    }

    #[tokio::test]
    async fn an_unknown_profile_name_is_an_error() {
        let (pool, _temp, _, _) = default_and_work().await;

        let unknown = args(&["app", "--profile", "Nope"]);
        assert_eq!(launch_profile(&pool, &unknown).await.unwrap_err().message, r#"No profile named "Nope""#);
        for name in ["work", ""] {
            let message = launch_profile(&pool, &args(&["app", "--profile", name])).await.unwrap_err().message;
            assert_eq!(message, format!("No profile named \"{name}\""));
        }
        let message = launch_profile(&pool, &args(&["app", "--profile"])).await.unwrap_err().message;
        assert_eq!(message, "--profile needs a profile name");

        pool.close().await;
    }

    async fn temp_pool() -> (SqlitePool, Temp) {
        let temp = Temp::new();
        (db::init_db(temp.join("claude.db")).await.unwrap(), temp)
    }

    #[tokio::test]
    async fn two_windows_with_two_profiles_each_resolve_their_own() {
        let (pool, _temp) = temp_pool().await;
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
    }

    #[tokio::test]
    async fn opening_or_focusing_a_window_makes_its_profile_the_one_a_plain_launch_opens() {
        let (pool, _temp, default, work) = default_and_work().await;
        let app = tauri::test::mock_app();
        let plain = args(&["app"]);

        // Work opens, Default opens, Work is focused.
        for profile in [&work, &default, &work] {
            open(app.handle(), &pool, profile).await.unwrap();
            assert_eq!(launch_profile(&pool, &plain).await.unwrap().id, profile.id);
        }

        pool.close().await;
    }

    #[tokio::test]
    async fn a_launch_waits_for_the_delete_lock_and_needs_a_started_app() {
        let (pool, temp, default, _) = default_and_work().await;
        let app = tauri::test::mock_app();
        let message = open_for_args(app.handle(), &args(&["app"])).await.unwrap_err().message;
        assert_eq!(message, "claude-lite is still starting, try again");

        app.manage(AppState::new(pool.clone(), temp.join("profiles")));
        let state = app.state::<AppState>();
        let deleting = state.deleting.lock().await;
        let plain = args(&["app"]);
        let mut launch = std::pin::pin!(open_for_args(app.handle(), &plain));
        let waited = tokio::time::timeout(std::time::Duration::from_millis(50), &mut launch).await;
        assert!(waited.is_err(), "the launch did not wait for the delete");
        assert!(app.webview_windows().is_empty());

        drop(deleting);
        launch.await.unwrap();
        assert!(app.get_webview_window(&label(&default.id)).is_some());

        pool.close().await;
    }

    #[tokio::test]
    async fn a_second_launch_opens_its_window_while_the_listener_keeps_its_thread() {
        let (pool, temp, _, work) = default_and_work().await;
        let app = tauri::test::mock_app();
        app.manage(AppState::new(pool.clone(), temp.join("profiles")));
        let handle = app.handle().clone();
        let (opened, wait) = std::sync::mpsc::channel();
        // As the plugin's listener does: called from a runtime worker that it never gives back.
        tauri::async_runtime::spawn(async move {
            second_launch(&handle, args(&["app", "--profile", "Work"]));
            let give_up = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while handle.webview_windows().is_empty() && std::time::Instant::now() < give_up {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            opened.send(handle.webview_windows().len()).unwrap();
        });

        let windows = tokio::task::spawn_blocking(move || wait.recv().unwrap()).await.unwrap();

        assert_eq!(windows, 1, "the window did not open while the listener held its thread");
        assert!(app.get_webview_window(&label(&work.id)).is_some(), "not the profile it named");
        pool.close().await;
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
    async fn three_profiles() -> (tauri::App<tauri::test::MockRuntime>, SqlitePool, Temp, [Profile; 3]) {
        let (pool, temp) = temp_pool().await;
        let a = db::list_profiles(&pool).await.unwrap().remove(0);
        let b = db::create_profile(&pool, "B", "subscription").await.unwrap();
        let c = db::create_profile(&pool, "C", "subscription").await.unwrap();
        (tauri::test::mock_app(), pool, temp, [a, b, c])
    }

    // The mock runtime keeps a destroyed window in `webview_windows()`, so the destroy itself
    // and the open-before-destroy order are only seen in the running app.
    #[tokio::test]
    async fn closing_the_only_window_opens_the_takeover_profile() {
        let (app, pool, _temp, [a, _, c]) = three_profiles().await;
        open(app.handle(), &pool, &a).await.unwrap();

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.get_webview_window(&label(&c.id)).is_some());
        pool.close().await;
    }

    #[tokio::test]
    async fn closing_one_of_two_windows_opens_no_other() {
        let (app, pool, _temp, [a, b, c]) = three_profiles().await;
        open(app.handle(), &pool, &a).await.unwrap();
        open(app.handle(), &pool, &b).await.unwrap();

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.get_webview_window(&label(&c.id)).is_none());
        pool.close().await;
    }

    #[tokio::test]
    async fn closing_a_profile_without_a_window_opens_nothing() {
        let (app, pool, _temp, [a, _, c]) = three_profiles().await;

        close(app.handle(), &pool, &a.id, &c).await.unwrap();

        assert!(app.webview_windows().is_empty());
        pool.close().await;
    }

    #[tokio::test]
    async fn opening_an_open_profile_gives_its_existing_window() {
        let (pool, _temp) = temp_pool().await;
        let app = tauri::test::mock_app();
        let home = db::list_profiles(&pool).await.unwrap().remove(0);

        open(app.handle(), &pool, &home).await.unwrap();
        // A second build of one label is an error in the mock runtime.
        assert!(open(app.handle(), &pool, &home).await.is_ok());
        assert_eq!(app.webview_windows().len(), 1);

        pool.close().await;
    }
}
