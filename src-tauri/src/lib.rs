mod commands;
mod db;
mod engine;
mod error;
mod state;
#[cfg(test)]
mod testing;
mod windows;

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // First, so a second launch hands its arguments over before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| windows::second_launch(app, args)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Initialize database
            let app_handle = app.handle().clone();
            let app_dir = app.path().app_data_dir().expect("Failed to get app data directory");
            let db_path = app_dir.join("claude.db");

            println!("App data directory: {:?}", app_dir);
            println!("Database path: {:?}", db_path);

            // A signal ends the app without a quit and does not reach the CLIs. Quit on it, so
            // the exit below ends them.
            #[cfg(unix)]
            {
                let app_handle = app_handle.clone();
                tauri::async_runtime::spawn(async move {
                    match engine::end_signal() {
                        Ok(signal) => signal.await,
                        Err(e) => return eprintln!("A signal will not end the CLIs: {}", e.message),
                    }
                    app_handle.exit(0);
                    // The signals stay caught, so a quit that hangs is ended on the next one.
                    if let Ok(signal) = engine::end_signal() {
                        signal.await;
                        engine::kill_all();
                        std::process::exit(1);
                    }
                });
            }

            // Initialize DB and state
            tauri::async_runtime::block_on(async move {
                let pool = db::init_db(db_path.clone()).await
                    .unwrap_or_else(|e| panic!("Failed to initialize database at {:?}: {}", db_path, e));
                app_handle.manage(AppState::new(pool, app_dir.join("profiles")));
                let args: Vec<String> = std::env::args().collect();
                if let Err(e) = windows::open_for_args(&app_handle, &args).await {
                    windows::report(&app_handle, &e.message, true);
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_profiles,
            commands::window_profile,
            commands::create_profile,
            commands::open_profile,
            commands::set_profile_api_key,
            commands::delete_profile,
            commands::profile_status,
            commands::login_profile,
            commands::get_mcp_config,
            commands::save_mcp_config,
            commands::list_projects,
            commands::create_project,
            commands::get_project,
            commands::get_project_settings,
            commands::update_project_settings,
            commands::delete_project,
            commands::pick_project_folder,
            commands::list_chats,
            commands::create_chat,
            commands::get_chat,
            commands::update_chat_title,
            commands::delete_chat,
            commands::list_messages,
            commands::send_message,
            commands::answer_permission,
            commands::set_chat_permission_mode,
            commands::generate_title,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|_, event| {
            // A quit, or the last window closed, mid-turn: the turn is not dropped, so its CLI
            // would run on.
            if let tauri::RunEvent::Exit = event {
                engine::kill_all();
            }
        });
}
