use crate::db;
use crate::db::models::{Chat, Message, ProjectSettings};
use crate::engine::{self, build_content, MessageContent, Session};
use crate::error::Result;
use crate::state::AppState;
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, serde::Serialize)]
struct StreamChunk<'a> {
    delta: &'a str,
    done: bool,
}

#[tauri::command]
pub async fn list_chats(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Vec<Chat>> {
    let chats = db::list_chats(&state.db, &state.active(), project_id).await?;
    Ok(chats)
}

#[tauri::command]
pub async fn create_chat(
    state: State<'_, AppState>,
    project_id: Option<String>,
) -> Result<Chat> {
    let chat = db::create_chat(&state.db, &state.active(), project_id).await?;
    Ok(chat)
}

#[tauri::command]
pub async fn get_chat(state: State<'_, AppState>, chat_id: String) -> Result<Chat> {
    let chat = db::get_chat(&state.db, &chat_id).await?;
    Ok(chat)
}

#[tauri::command]
pub async fn update_chat_title(
    state: State<'_, AppState>,
    chat_id: String,
    title: String,
) -> Result<()> {
    db::update_chat_title(&state.db, &chat_id, title).await?;
    Ok(())
}

#[tauri::command]
pub async fn delete_chat(state: State<'_, AppState>, chat_id: String) -> Result<()> {
    db::delete_chat(&state.db, &chat_id).await?;
    Ok(())
}

#[tauri::command]
pub async fn list_messages(state: State<'_, AppState>, chat_id: String) -> Result<Vec<Message>> {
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

#[tauri::command]
pub async fn send_message(
    app: AppHandle,
    state: State<'_, AppState>,
    chat_id: String,
    content: String,
    project_id: Option<String>,
    model: Option<String>,
    images: Option<Vec<MessageImage>>,
    extended_thinking: Option<bool>,
    documents: Option<Vec<MessageDocument>>,
) -> Result<Message> {
    // A chat runs as the profile that owns it, whichever profile is on screen.
    let profile = state
        .engine_profile(&db::chat_profile_id(&state.db, &chat_id).await?)
        .await?;

    // Get settings
    let mut settings = if let Some(pid) = &project_id {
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
    user_message.extended_thinking = Some(if extended_thinking.unwrap_or(false) { 1 } else { 0 });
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
    let assistant_content = loop {
        let result = engine::run(
            &profile,
            &session,
            &settings.model,
            settings.system_prompt.as_deref(),
            &content,
            |delta| {
                let _ = app.emit("stream_chunk", StreamChunk { delta, done: false });
            },
        )
        .await;
        match result {
            // A chat with messages but no CLI session: it predates the CLI engine, or its first
            // turn never reached the CLI. Start its session now; Claude will not see the
            // earlier messages. The text is the CLI's own (asserted in engine's real-CLI test).
            Err(e) if matches!(session, Session::Resume(_))
                && e.message.contains("No conversation found") =>
            {
                session = Session::New(chat_id.clone());
            }
            other => break other?,
        }
    };
    let _ = app.emit("stream_chunk", StreamChunk { delta: "", done: true });

    // Save assistant message
    let assistant_message = Message::new_assistant(chat_id.clone(), assistant_content);
    db::create_message(&state.db, assistant_message.clone()).await?;

    Ok(assistant_message)
}

#[tauri::command]
pub async fn generate_title(
    state: State<'_, AppState>,
    user_message: String,
    assistant_response: String,
) -> Result<String> {
    let prompt = format!(
        "Based on this conversation, generate a concise 3-5 word title that captures the main topic. Return ONLY the title, no quotes or extra text.\n\nUser: {}\n\nAssistant: {}",
        user_message,
        assistant_response.chars().take(500).collect::<String>() // Limit assistant response length
    );
    let profile = state.engine_profile(&state.active()).await?;
    let title = engine::run(
        &profile,
        &Session::Ephemeral,
        "haiku",
        None,
        &MessageContent::Text(prompt),
        |_| {},
    )
    .await?;
    Ok(title.trim().to_string())
}
