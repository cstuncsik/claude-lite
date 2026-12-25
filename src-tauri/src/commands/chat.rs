use crate::db;
use crate::db::models::{Chat, Message, ProjectSettings};
use crate::engine::{self, build_content, MessageContent, Session, Tools};
use crate::error::{AppError, Result};
use crate::state::AppState;
use crate::windows;
use std::future::Future;
use std::path::PathBuf;
use tauri::{Emitter, Manager, Runtime, State, WebviewWindow};
use tokio::sync::mpsc;

#[derive(Clone, serde::Serialize)]
struct StreamChunk<'a> {
    chat_id: &'a str,
    #[serde(flatten)]
    event: &'a engine::Event,
}

/// Addresses a turn's event to the chat's window: text, tool inputs and permission prompts
/// belong to one profile. Other windows are kept out because the frontend listens with that
/// target (`onStreamChunk`).
fn emit_chunk<R: Runtime>(window: &WebviewWindow<R>, chat_id: &str, event: &engine::Event) {
    let _ = window.emit_to(window.label(), "stream_chunk", StreamChunk { chat_id, event });
}

#[tauri::command]
pub async fn list_chats(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<Chat>> {
    let profile_id = windows::profile_of(window.label())?;
    let chats = db::list_chats(&state.db, &profile_id, project_id).await?;
    Ok(chats)
}

#[tauri::command]
pub async fn create_chat(
    window: WebviewWindow,
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Chat> {
    let profile_id = windows::profile_of(window.label())?;
    let chat = db::create_chat(&state.db, &profile_id, project_id).await?;
    Ok(chat)
}

#[tauri::command]
pub async fn get_chat(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<Chat> {
    own_chat(&state, window.label(), &chat_id).await?;
    let chat = db::get_chat(&state.db, &chat_id).await?;
    Ok(chat)
}

#[tauri::command]
pub async fn update_chat_title(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
    title: String,
) -> Result<()> {
    own_chat(&state, window.label(), &chat_id).await?;
    db::update_chat_title(&state.db, &chat_id, title).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_chat(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<()> {
    delete_own_chat(&state, window.label(), &chat_id).await
}

/// Deletes the window's own chat. One that is already gone is deleted too: that is a second
/// click on the button, or a list that is behind, and the list drops its row on success.
async fn delete_own_chat(state: &AppState, window_label: &str, chat_id: &str) -> Result<()> {
    match own_chat(state, window_label, chat_id).await {
        Err(e) if e.message == db::CHAT_DELETED => return Ok(()),
        owned => owned?,
    };
    db::delete_chat(&state.db, chat_id).await?;
    Ok(())
}

#[tauri::command]
pub async fn list_messages(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
) -> Result<Vec<Message>> {
    own_chat(&state, window.label(), &chat_id).await?;
    let messages = db::list_messages(&state.db, &chat_id).await?;
    Ok(messages)
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct MessageImage {
    data: String,
    media_type: String,
}

#[derive(serde::Deserialize, serde::Serialize)]
pub struct MessageDocument {
    data: String,
    media_type: String,
    name: String,
}

fn check_effort(effort: Option<&str>) -> Result<()> {
    match effort {
        Some(effort) if !engine::EFFORTS.contains(&effort) => Err(AppError {
            message: format!("Unknown effort: {effort}"),
        }),
        _ => Ok(()),
    }
}

/// What goes into `messages.blocks`: the turn as JSON when it has more than text.
fn stored_blocks(blocks: &[engine::Block]) -> Result<Option<String>> {
    Ok(engine::has_more_than_text(blocks).then(|| serde_json::to_string(blocks)).transpose()?)
}

/// The chat's profile. Refuses a chat of another profile than the window's: the id comes from
/// the page, and a chat is read, changed and run only from its own profile's window.
async fn own_chat(state: &AppState, window_label: &str, chat_id: &str) -> Result<String> {
    let own = windows::profile_of(window_label)?;
    let profile_id = db::chat_profile_id(&state.db, chat_id).await?;
    if own != profile_id {
        return Err(AppError {
            message: "This chat belongs to another profile".to_string(),
        });
    }
    Ok(profile_id)
}

/// How often a running turn asks whether its window is still there.
pub(super) const WINDOW_CHECK: std::time::Duration = std::time::Duration::from_millis(100);

/// Runs a turn until it is done or its window is gone, whichever comes first. A turn that is
/// dropped takes its CLI process with it.
// ponytail: asks every `WINDOW_CHECK` instead of listening for the window's Destroyed event: the runtime
// drops, without a word, a listener added while the window is closing. A window closed and
// opened again within that time keeps its turn.
pub(super) async fn until_closed<T>(is_open: impl Fn() -> bool, turn: impl Future<Output = Result<T>>) -> Result<T> {
    let closed = async {
        while is_open() {
            tokio::time::sleep(WINDOW_CHECK).await;
        }
    };
    tokio::select! {
        // In this order, so a turn in a window that is already gone never starts the CLI.
        biased;
        _ = closed => Err(AppError {
            message: "The window was closed".to_string(),
        }),
        result = turn => result,
    }
}

/// False once the window is gone: closed by the user, or by a delete of its profile.
pub(super) fn is_open(window: &WebviewWindow) -> impl Fn() -> bool + '_ {
    || window.app_handle().get_webview_window(window.label()).is_some()
}

#[tauri::command]
pub async fn send_message(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
    content: String,
    project_id: Option<String>,
    model: Option<String>,
    images: Option<Vec<MessageImage>>,
    effort: Option<String>,
    documents: Option<Vec<MessageDocument>>,
) -> Result<Message> {
    check_effort(effort.as_deref())?;

    let profile_id = own_chat(&state, window.label(), &chat_id).await?;
    let profile = state.engine_profile(&profile_id).await?;
    let _running = state.run_as(&profile_id);

    // A chat with a folder gets tools, and works in that folder.
    let chat = db::get_chat(&state.db, &chat_id).await?;
    let (answer, answers) = mpsc::unbounded_channel();
    let mut tools = match chat.cwd.map(PathBuf::from) {
        Some(cwd) if cwd.is_dir() => {
            // Also stops a chat made before folders were checked, and a folder that has become
            // a link to the app's data since.
            super::projects::check_folder(&cwd, state.data_dir())?;
            Some(Tools { cwd, permission_mode: chat.permission_mode, answers })
        }
        Some(cwd) => {
            return Err(AppError {
                message: format!("This chat's project folder is missing: {}", cwd.display()),
            })
        }
        None => None,
    };

    // Get settings
    let mut settings = if let Some(pid) = &project_id {
        super::projects::own_project(&state, window.label(), pid).await?;
        let project = db::get_project(&state.db, pid).await?;
        serde_json::from_str(&project.settings_json)?
    } else {
        ProjectSettings::default()
    };

    // Override model if provided
    if let Some(m) = model {
        settings.model = m;
    }

    // Save user message with images, documents and metadata
    let images_json = images.as_ref().map(|imgs| serde_json::to_string(imgs).ok()).flatten();
    let documents_json = documents.as_ref().map(|docs| serde_json::to_string(docs).ok()).flatten();
    let mut user_message = Message::new_user(chat_id.clone(), content);
    user_message.images = images_json;
    user_message.documents = documents_json;
    user_message.model = Some(settings.model.clone());
    db::create_message(&state.db, user_message.clone()).await?;

    // The CLI keeps the history itself, in a session that shares the chat's id.
    let first_turn = db::list_messages(&state.db, &chat_id).await?.len() == 1;
    let mut session = if first_turn {
        Session::New(chat_id.clone())
    } else {
        Session::Resume(chat_id.clone())
    };
    let content = build_content(
        &user_message.content,
        user_message.images.as_deref(),
        user_message.documents.as_deref(),
    );

    // Stream response from Claude
    state.answers.lock().unwrap().insert(chat_id.clone(), (profile_id.clone(), answer));
    let result = loop {
        let turn = engine::run(
            &profile,
            &session,
            &settings.model,
            effort.as_deref(),
            settings.system_prompt.as_deref(),
            &content,
            tools.as_mut(),
            |event| emit_chunk(&window, &chat_id, event),
        );
        let result = until_closed(is_open(&window), turn).await;
        match result {
            // A chat with messages but no CLI session: it predates the CLI engine, or its first
            // turn never reached the CLI. Start its session now; Claude will not see the
            // earlier messages. The text is the CLI's own (asserted in engine's real-CLI test).
            Err(e) if matches!(session, Session::Resume(_))
                && e.message.contains("No conversation found") =>
            {
                session = Session::New(chat_id.clone());
            }
            other => break other,
        }
    };
    state.answers.lock().unwrap().remove(&chat_id);
    let blocks = result?;

    // Save assistant message
    let mut assistant_message = Message::new_assistant(chat_id.clone(), engine::text_of(&blocks));
    assistant_message.blocks = stored_blocks(&blocks)?;
    db::create_message(&state.db, assistant_message.clone()).await?;

    Ok(assistant_message)
}

/// The user's Allow or Deny for a permission prompt of the chat's running turn.
#[tauri::command]
pub fn answer_permission(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
    request_id: String,
    allow: bool,
) -> Result<()> {
    answer(&state, window.label(), &chat_id, request_id, allow)
}

/// Hands the answer to the chat's running turn, from a window of the turn's profile only. The
/// turn says whose it is, not the stored chat: that can be gone by now, deleted with its
/// project while the prompt is still on screen.
fn answer(state: &AppState, window_label: &str, chat_id: &str, request_id: String, allow: bool) -> Result<()> {
    let own = windows::profile_of(window_label)?;
    let waiting = state.answers.lock().unwrap();
    let sent = waiting
        .get(chat_id)
        .filter(|(profile_id, _)| *profile_id == own)
        .map(|(_, answer)| answer.send((request_id, allow)));
    match sent {
        Some(Ok(())) => Ok(()),
        _ => Err(AppError {
            message: "This chat is not waiting for a permission answer".to_string(),
        }),
    }
}

#[tauri::command]
pub async fn set_chat_permission_mode(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
    mode: String,
) -> Result<()> {
    own_chat(&state, window.label(), &chat_id).await?;
    if !engine::PERMISSION_MODES.contains(&mode.as_str()) {
        return Err(AppError {
            message: format!("Unknown permission mode: {mode}"),
        });
    }
    db::set_chat_permission_mode(&state.db, &chat_id, &mode).await?;
    Ok(())
}

#[tauri::command]
pub async fn generate_title(
    window: WebviewWindow,
    state: State<'_, AppState>,
    chat_id: String,
    user_message: String,
    assistant_response: String,
) -> Result<String> {
    let prompt = format!(
        "Based on this conversation, generate a concise 3-5 word title that captures the main topic. Return ONLY the title, no quotes or extra text.\n\nUser: {}\n\nAssistant: {}",
        user_message,
        assistant_response.chars().take(500).collect::<String>() // Limit assistant response length
    );
    let profile_id = own_chat(&state, window.label(), &chat_id).await?;
    let profile = state.engine_profile(&profile_id).await?;
    let _running = state.run_as(&profile_id);
    let content = MessageContent::Text(prompt);
    let turn = engine::run(&profile, &Session::Ephemeral, "haiku", None, None, &content, None, |_| {});
    let title = until_closed(is_open(&window), turn).await?;
    Ok(engine::text_of(&title).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Block;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use tokio::time::timeout;

    const SECOND: std::time::Duration = std::time::Duration::from_secs(1);

    #[test]
    fn an_effort_the_cli_does_not_know_is_refused() {
        assert_eq!(check_effort(Some("bogus")).unwrap_err().message, "Unknown effort: bogus");
        for effort in ["low", "medium", "high", "xhigh", "max"] {
            check_effort(Some(effort)).expect(effort);
        }
        check_effort(None).unwrap();
    }

    /// A turn that never answers, and says when it was dropped.
    async fn endless_turn(dropped: Arc<AtomicBool>) -> Result<()> {
        struct OnDrop(Arc<AtomicBool>);
        impl Drop for OnDrop {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let _guard = OnDrop(dropped);
        std::future::pending().await
    }

    #[tokio::test]
    async fn a_turn_ends_when_its_window_is_closed() {
        let open = Arc::new(AtomicBool::new(true));
        let dropped = Arc::new(AtomicBool::new(false));
        let close = open.clone();
        tokio::spawn(async move { close.store(false, Ordering::SeqCst) });

        let turn = endless_turn(dropped.clone());
        let result = timeout(SECOND, until_closed(|| open.load(Ordering::SeqCst), turn)).await;

        let message = result.expect("the turn outlived its window").unwrap_err().message;
        assert_eq!(message, "The window was closed");
        assert!(dropped.load(Ordering::SeqCst));
    }

    // Run many times: without the fixed order, the turn would start in about half of them.
    #[tokio::test]
    async fn a_turn_never_starts_in_a_window_that_is_already_closed() {
        for _ in 0..50 {
            let started = AtomicBool::new(false);
            let turn = async {
                started.store(true, Ordering::SeqCst);
                Ok(())
            };

            let message = until_closed(|| false, turn).await.unwrap_err().message;

            assert_eq!(message, "The window was closed");
            assert!(!started.load(Ordering::SeqCst));
        }
    }

    #[tokio::test]
    async fn a_turn_in_an_open_window_gives_its_own_result() {
        assert_eq!(until_closed(|| true, async { Ok(7) }).await.unwrap(), 7);
        let failed: Result<()> = Err(AppError { message: "Not logged in".to_string() });
        assert_eq!(until_closed(|| true, async { failed }).await.unwrap_err().message, "Not logged in");
    }

    #[tokio::test]
    async fn a_turn_longer_than_one_check_of_its_open_window_still_finishes() {
        let turn = async {
            tokio::time::sleep(WINDOW_CHECK * 3).await;
            Ok(7)
        };

        assert_eq!(until_closed(|| true, turn).await.unwrap(), 7);
    }

    #[tokio::test]
    async fn a_permission_answer_reaches_the_turn_from_its_own_profiles_window_only() {
        let (state, _temp) = crate::testing::state().await;
        let (to_turn, mut answers) = mpsc::unbounded_channel();
        // No chat "c1" is stored: it went with its project, and its prompt is still on screen.
        state.answers.lock().unwrap().insert("c1".to_string(), ("p1".to_string(), to_turn));

        answer(&state, "profile-p1", "c1", "r1".to_string(), true).unwrap();
        assert_eq!(answers.try_recv().unwrap(), ("r1".to_string(), true));

        for (window, chat) in [("profile-p2", "c1"), ("profile-p1", "c2")] {
            let message = answer(&state, window, chat, "r2".to_string(), true).unwrap_err().message;
            assert_eq!(message, "This chat is not waiting for a permission answer");
        }
        let message = answer(&state, "main", "c1", "r2".to_string(), true).unwrap_err().message;
        assert_eq!(message, "This window does not belong to a profile");
        assert!(answers.try_recv().is_err(), "an answer from another window reached the turn");
    }

    #[tokio::test]
    async fn a_chat_runs_only_as_its_own_profile_in_its_own_window() {
        let (state, temp) = crate::testing::state().await;
        let pool = &state.db;
        // Subscription profiles: nothing here reads the keychain.
        let home = db::list_profiles(&pool).await.unwrap().remove(0).id;
        let work = db::create_profile(&pool, "Work", "subscription").await.unwrap().id;
        let chat_h = db::create_chat(&pool, &home, None).await.unwrap().id;
        let chat_w = db::create_chat(&pool, &work, None).await.unwrap().id;
        let (home_window, work_window) = (windows::label(&home), windows::label(&work));

        assert_eq!(own_chat(&state, &home_window, &chat_h).await.unwrap(), home);
        assert_eq!(own_chat(&state, &work_window, &chat_w).await.unwrap(), work);
        // What a turn then runs as. `engine::Profile` has no Debug, on purpose: it can hold a key.
        let profile = state.engine_profile(&work).await.ok().unwrap();
        assert_eq!(profile.config_dir, temp.join("profiles").join(&work));
        assert!(profile.api_key.is_none());

        for (window, chat) in [(&work_window, &chat_h), (&home_window, &chat_w)] {
            let message = own_chat(&state, window, chat).await.unwrap_err().message;
            assert_eq!(message, "This chat belongs to another profile");
        }
        let message = own_chat(&state, "main", &chat_h).await.unwrap_err().message;
        assert_eq!(message, "This window does not belong to a profile");
        assert!(own_chat(&state, &home_window, "nope").await.is_err());
    }

    #[tokio::test]
    async fn a_chat_that_is_already_gone_is_deleted() {
        let (state, _temp) = crate::testing::state().await;
        let home = db::list_profiles(&state.db).await.unwrap().remove(0).id;
        let work = db::create_profile(&state.db, "Work", "subscription").await.unwrap().id;
        let chat = db::create_chat(&state.db, &work, None).await.unwrap().id;
        let (home_window, work_window) = (windows::label(&home), windows::label(&work));

        // Not from another profile's window, nor from one without a profile.
        let message = delete_own_chat(&state, &home_window, &chat).await.unwrap_err().message;
        assert_eq!(message, "This chat belongs to another profile");
        assert!(delete_own_chat(&state, "main", &chat).await.is_err());
        assert_eq!(db::list_chats(&state.db, &work, None).await.unwrap().len(), 1);

        delete_own_chat(&state, &work_window, &chat).await.unwrap();
        assert!(db::list_chats(&state.db, &work, None).await.unwrap().is_empty());
        // A second click on the button, or a list that is behind.
        delete_own_chat(&state, &work_window, &chat).await.unwrap();
        // Still not from a window without a profile.
        let message = delete_own_chat(&state, "main", &chat).await.unwrap_err().message;
        assert_eq!(message, "This window does not belong to a profile");
    }

    #[test]
    fn a_turn_s_events_reach_only_its_own_window() {
        use tauri::{Listener, WebviewUrl, WebviewWindowBuilder};
        let app = tauri::test::mock_app();
        let heard = Arc::new(std::sync::Mutex::new(Vec::new()));
        let window = |label: &'static str| {
            let window = WebviewWindowBuilder::new(app.handle(), label, WebviewUrl::default()).build().unwrap();
            let heard = heard.clone();
            window.listen("stream_chunk", move |event| {
                heard.lock().unwrap().push((label, event.payload().to_string()));
            });
            window
        };
        let (home, _work) = (window("profile-home"), window("profile-work"));

        emit_chunk(&home, "c1", &engine::Event::Text { delta: "hi".into() });

        let chunk = r#"{"chat_id":"c1","kind":"text","delta":"hi"}"#.to_string();
        assert_eq!(*heard.lock().unwrap(), [("profile-home", chunk)]);
    }

    #[test]
    fn only_a_turn_with_more_than_text_is_stored_as_blocks() {
        let text = || Block::Text { text: "hi".into() };
        let thinking = Block::Thinking { text: "hm".into() };
        assert_eq!(
            stored_blocks(&[thinking, text()]).unwrap().as_deref(),
            Some(r#"[{"type":"thinking","text":"hm"},{"type":"text","text":"hi"}]"#)
        );
        assert_eq!(stored_blocks(&[text()]).unwrap(), None);
    }
}
