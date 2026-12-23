mod commands;
mod db;
mod engine;
mod error;
mod state;
mod windows;

use state::AppState;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // Initialize database
            let app_handle = app.handle().clone();
            let app_dir = app.path().app_data_dir().expect("Failed to get app data directory");
            let db_path = app_dir.join("claude.db");

            println!("App data directory: {:?}", app_dir);
            println!("Database path: {:?}", db_path);

            // Initialize DB and state
            tauri::async_runtime::block_on(async move {
                let pool = db::init_db(db_path.clone()).await
                    .unwrap_or_else(|e| panic!("Failed to initialize database at {:?}: {}", db_path, e));
                app_handle.manage(AppState {
                    db: pool.clone(),
                    profiles_dir: app_dir.join("profiles"),
                    answers: Default::default(),
                    deleting: Default::default(),
                });
                let profile = db::last_used_profile(&pool, None)
                    .await
                    .ok()
                    .flatten()
                    .expect("init_db leaves at least one profile");
                windows::open(&app_handle, &pool, &profile)
                    .await
                    .unwrap_or_else(|e| panic!("Failed to open the window: {}", e.message));
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_profiles,
            commands::active_profile,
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
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
