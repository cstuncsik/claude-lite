pub mod models;

use anyhow::{Context, Result};
use chrono::Utc;
use models::{Chat, Message, Profile, Project, ProjectSettings};
use sqlx::sqlite::SqlitePool;
use std::path::PathBuf;

const SCHEMA: &str = include_str!("schema.sql");

pub async fn init_db(db_path: PathBuf) -> Result<SqlitePool> {
    // Create parent directory if it doesn't exist
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)
            .context("Failed to create database directory")?;
    }

    // Use sqlite:// URL format with absolute path
    let db_url = format!("sqlite:{}?mode=rwc", db_path.display());
    let pool = SqlitePool::connect(&db_url)
        .await
        .context("Failed to connect to database")?;

    // Run schema
    sqlx::raw_sql(SCHEMA)
        .execute(&pool)
        .await
        .context("Failed to initialize database schema")?;
    migrate(&pool).await.context("Failed to migrate database")?;

    Ok(pool)
}

async fn migrate(pool: &SqlitePool) -> Result<()> {
    // Older databases lack these columns, and SQLite has no ADD COLUMN IF NOT EXISTS.
    const PROFILE: &str = "TEXT REFERENCES profiles(id) ON DELETE CASCADE";
    for (table, column, definition) in [
        ("projects", "profile_id", PROFILE),
        ("chats", "profile_id", PROFILE),
        ("chats", "cwd", "TEXT"),
        ("chats", "permission_mode", "TEXT NOT NULL DEFAULT 'manual'"),
        ("messages", "blocks", "TEXT"),
    ] {
        let columns: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = '{column}'"
        ))
        .fetch_one(pool)
        .await?;
        if columns == 0 {
            sqlx::query(&format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"))
                .execute(pool)
                .await?;
        }
    }

    // There is always at least one profile, and it adopts whatever existed before profiles did.
    let first = match list_profiles(pool).await?.into_iter().next() {
        Some(profile) => profile,
        None => create_profile(pool, "Default", "subscription").await?,
    };
    for table in ["projects", "chats"] {
        sqlx::query(&format!("UPDATE {table} SET profile_id = ? WHERE profile_id IS NULL"))
            .bind(&first.id)
            .execute(pool)
            .await?;
    }

    Ok(())
}

// Profile queries
pub async fn create_profile(pool: &SqlitePool, name: &str, auth_kind: &str) -> Result<Profile> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO profiles (id, name, auth_kind, created_at, last_used_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(name)
    .bind(auth_kind)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Profile {
        id,
        name: name.to_string(),
        auth_kind: auth_kind.to_string(),
        created_at: now,
    })
}

pub async fn list_profiles(pool: &SqlitePool) -> Result<Vec<Profile>> {
    let profiles = sqlx::query_as::<_, Profile>(
        "SELECT id, name, auth_kind, created_at FROM profiles ORDER BY created_at ASC",
    )
    .fetch_all(pool)
    .await?;

    Ok(profiles)
}

pub async fn get_profile(pool: &SqlitePool, profile_id: &str) -> Result<Profile> {
    let profile = sqlx::query_as::<_, Profile>(
        "SELECT id, name, auth_kind, created_at FROM profiles WHERE id = ?",
    )
    .bind(profile_id)
    .fetch_one(pool)
    .await?;

    Ok(profile)
}

/// The profile to open with: the one whose window was opened last. `except` leaves one out.
pub async fn last_used_profile(pool: &SqlitePool, except: Option<&str>) -> Result<Option<Profile>> {
    let profile = sqlx::query_as::<_, Profile>(
        "SELECT id, name, auth_kind, created_at FROM profiles WHERE id IS NOT ? ORDER BY last_used_at DESC LIMIT 1",
    )
    .bind(except)
    .fetch_optional(pool)
    .await?;

    Ok(profile)
}

pub async fn touch_profile(pool: &SqlitePool, profile_id: &str) -> Result<()> {
    let updated = sqlx::query("UPDATE profiles SET last_used_at = ? WHERE id = ?")
        .bind(Utc::now().to_rfc3339())
        .bind(profile_id)
        .execute(pool)
        .await?;
    anyhow::ensure!(updated.rows_affected() == 1, "Profile not found");

    Ok(())
}

/// Deletes the profile and, through the foreign keys, its projects, chats and messages.
pub async fn delete_profile(pool: &SqlitePool, profile_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM profiles WHERE id = ?")
        .bind(profile_id)
        .execute(pool)
        .await?;

    Ok(())
}

// Project queries
pub async fn create_project(pool: &SqlitePool, profile_id: &str, name: String) -> Result<Project> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let settings = ProjectSettings::default();
    let settings_json = serde_json::to_string(&settings)?;

    sqlx::query(
        "INSERT INTO projects (id, profile_id, name, settings_json, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(profile_id)
    .bind(&name)
    .bind(&settings_json)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Project {
        id,
        name,
        settings_json,
        created_at: now.clone(),
        updated_at: now,
    })
}

pub async fn list_projects(pool: &SqlitePool, profile_id: &str) -> Result<Vec<Project>> {
    let projects = sqlx::query_as::<_, Project>(
        "SELECT id, name, settings_json, created_at, updated_at FROM projects WHERE profile_id = ? ORDER BY updated_at DESC",
    )
    .bind(profile_id)
    .fetch_all(pool)
    .await?;

    Ok(projects)
}

/// What a command on a project that is gone says, in place of the database's own error.
pub const PROJECT_DELETED: &str = "This project was deleted";

pub async fn get_project(pool: &SqlitePool, project_id: &str) -> Result<Project> {
    sqlx::query_as::<_, Project>(
        "SELECT id, name, settings_json, created_at, updated_at FROM projects WHERE id = ?",
    )
    .bind(project_id)
    .fetch_optional(pool)
    .await?
    .context(PROJECT_DELETED)
}

/// The profile a project belongs to.
pub async fn project_profile_id(pool: &SqlitePool, project_id: &str) -> Result<String> {
    sqlx::query_scalar("SELECT profile_id FROM projects WHERE id = ?")
        .bind(project_id)
        .fetch_optional(pool)
        .await?
        .context(PROJECT_DELETED)
}

pub async fn update_project_settings(
    pool: &SqlitePool,
    project_id: &str,
    settings: ProjectSettings,
) -> Result<()> {
    let settings_json = serde_json::to_string(&settings)?;
    let now = Utc::now().to_rfc3339();

    sqlx::query("UPDATE projects SET settings_json = ?, updated_at = ? WHERE id = ?")
        .bind(settings_json)
        .bind(now)
        .bind(project_id)
        .execute(pool)
        .await?;

    Ok(())
}

pub async fn delete_project(pool: &SqlitePool, project_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM projects WHERE id = ?")
        .bind(project_id)
        .execute(pool)
        .await?;

    Ok(())
}

// Chat queries
pub async fn create_chat(
    pool: &SqlitePool,
    profile_id: &str,
    project_id: Option<String>,
) -> Result<Chat> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let title = "New Chat".to_string();
    // The chat keeps the folder its project has now, whatever the project is pointed at later.
    let cwd = match &project_id {
        Some(pid) => {
            // Not found for another profile's project: a chat never lands in one. That takes
            // a made-up id, so the message names what the user can run into.
            let settings_json: String = sqlx::query_scalar(
                "SELECT settings_json FROM projects WHERE id = ? AND profile_id = ?",
            )
            .bind(pid)
            .bind(profile_id)
            .fetch_optional(pool)
            .await?
            .context(PROJECT_DELETED)?;
            serde_json::from_str::<ProjectSettings>(&settings_json)?.folder
        }
        None => None,
    };

    sqlx::query(
        "INSERT INTO chats (id, profile_id, project_id, title, cwd, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(profile_id)
    .bind(&project_id)
    .bind(&title)
    .bind(&cwd)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Chat {
        id,
        project_id,
        title,
        cwd,
        permission_mode: "manual".to_string(),
        created_at: now.clone(),
        updated_at: now,
    })
}

pub async fn list_chats(
    pool: &SqlitePool,
    profile_id: &str,
    project_id: Option<String>,
) -> Result<Vec<Chat>> {
    let chats = if let Some(pid) = project_id {
        sqlx::query_as::<_, Chat>(
            "SELECT id, project_id, title, cwd, permission_mode, created_at, updated_at FROM chats WHERE project_id = ? AND profile_id = ? ORDER BY updated_at DESC",
        )
        .bind(pid)
        .bind(profile_id)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, Chat>(
            "SELECT id, project_id, title, cwd, permission_mode, created_at, updated_at FROM chats WHERE project_id IS NULL AND profile_id = ? ORDER BY updated_at DESC",
        )
        .bind(profile_id)
        .fetch_all(pool)
        .await?
    };

    Ok(chats)
}

/// What a command on a chat that is gone says, in place of the database's own error.
pub const CHAT_DELETED: &str = "This chat was deleted";

pub async fn get_chat(pool: &SqlitePool, chat_id: &str) -> Result<Chat> {
    sqlx::query_as::<_, Chat>(
        "SELECT id, project_id, title, cwd, permission_mode, created_at, updated_at FROM chats WHERE id = ?",
    )
    .bind(chat_id)
    .fetch_optional(pool)
    .await?
    .context(CHAT_DELETED)
}

/// The profile a chat belongs to: its CLI session lives in that profile's config dir.
pub async fn chat_profile_id(pool: &SqlitePool, chat_id: &str) -> Result<String> {
    sqlx::query_scalar("SELECT profile_id FROM chats WHERE id = ?")
        .bind(chat_id)
        .fetch_optional(pool)
        .await?
        .context(CHAT_DELETED)
}

pub async fn update_chat_title(pool: &SqlitePool, chat_id: &str, title: String) -> Result<()> {
    let now = Utc::now().to_rfc3339();

    sqlx::query("UPDATE chats SET title = ?, updated_at = ? WHERE id = ?")
        .bind(title)
        .bind(now)
        .bind(chat_id)
        .execute(pool)
        .await?;

    Ok(())
}

pub async fn set_chat_permission_mode(pool: &SqlitePool, chat_id: &str, mode: &str) -> Result<()> {
    sqlx::query("UPDATE chats SET permission_mode = ? WHERE id = ?")
        .bind(mode)
        .bind(chat_id)
        .execute(pool)
        .await?;

    Ok(())
}

pub async fn delete_chat(pool: &SqlitePool, chat_id: &str) -> Result<()> {
    sqlx::query("DELETE FROM chats WHERE id = ?")
        .bind(chat_id)
        .execute(pool)
        .await?;

    Ok(())
}

// Message queries
pub async fn create_message(pool: &SqlitePool, message: Message) -> Result<()> {
    let now = Utc::now().to_rfc3339();

    sqlx::query(
        "INSERT INTO messages (id, chat_id, role, content, images, documents, model, blocks, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&message.id)
    .bind(&message.chat_id)
    .bind(&message.role)
    .bind(&message.content)
    .bind(&message.images)
    .bind(&message.documents)
    .bind(&message.model)
    .bind(&message.blocks)
    .bind(&message.created_at)
    .execute(pool)
    .await
    // The only foreign key of a message is its chat: gone, when a turn ends after its chat
    // was deleted, alone or with its project.
    .map_err(|e| match e.as_database_error() {
        Some(db) if db.is_foreign_key_violation() => anyhow::anyhow!(CHAT_DELETED),
        _ => e.into(),
    })?;

    // Update chat's updated_at timestamp
    sqlx::query("UPDATE chats SET updated_at = ? WHERE id = ?")
        .bind(now)
        .bind(&message.chat_id)
        .execute(pool)
        .await?;

    Ok(())
}

pub async fn list_messages(pool: &SqlitePool, chat_id: &str) -> Result<Vec<Message>> {
    let messages = sqlx::query_as::<_, Message>(
        "SELECT id, chat_id, role, content, images, documents, model, blocks, created_at FROM messages WHERE chat_id = ? ORDER BY created_at ASC",
    )
    .bind(chat_id)
    .fetch_all(pool)
    .await?;

    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;

    #[tokio::test]
    async fn profiles_scope_projects_and_chats_and_cascade_on_delete() {
        let temp = Temp::new();
        let path = temp.join("claude.db");
        let pool = init_db(path.clone()).await.unwrap();

        let profiles = list_profiles(&pool).await.unwrap();
        assert_eq!(profiles.len(), 1, "a fresh database gets a default profile");
        let home = &profiles[0].id;
        let work = create_profile(&pool, "Work", "api_key").await.unwrap().id;
        assert!(create_profile(&pool, "Work", "api_key").await.is_err(), "names are unique");
        assert!(create_profile(&pool, "X", "oauth").await.is_err(), "auth kind is checked");

        let home_chat = create_chat(&pool, home, None).await.unwrap();
        let work_project = create_project(&pool, &work, "P".to_string()).await.unwrap();
        let work_chat = create_chat(&pool, &work, Some(work_project.id.clone())).await.unwrap();

        let ids = |chats: Vec<Chat>| chats.into_iter().map(|c| c.id).collect::<Vec<_>>();
        assert_eq!(ids(list_chats(&pool, home, None).await.unwrap()), [home_chat.id.clone()]);
        assert!(list_chats(&pool, &work, None).await.unwrap().is_empty());
        assert!(list_projects(&pool, home).await.unwrap().is_empty());
        assert_eq!(list_projects(&pool, &work).await.unwrap().len(), 1);
        assert_eq!(chat_profile_id(&pool, &work_chat.id).await.unwrap(), work);

        // A project's chats are listed and created only under the project's own profile.
        let in_project = Some(work_project.id.clone());
        assert_eq!(ids(list_chats(&pool, &work, in_project.clone()).await.unwrap()), [work_chat.id.clone()]);
        assert!(list_chats(&pool, home, in_project.clone()).await.unwrap().is_empty());
        assert!(create_chat(&pool, home, in_project).await.is_err());

        touch_profile(&pool, &work).await.unwrap();
        assert_eq!(last_used_profile(&pool, None).await.unwrap().unwrap().id, work);
        touch_profile(&pool, home).await.unwrap();
        assert_eq!(&last_used_profile(&pool, None).await.unwrap().unwrap().id, home);
        assert_eq!(last_used_profile(&pool, Some(home)).await.unwrap().unwrap().id, work);
        assert!(touch_profile(&pool, "nope").await.is_err());

        delete_profile(&pool, &work).await.unwrap();
        assert!(get_chat(&pool, &work_chat.id).await.is_err(), "chats go with their profile");
        assert!(get_chat(&pool, &home_chat.id).await.is_ok());
        assert!(last_used_profile(&pool, Some(home)).await.unwrap().is_none(), "the only profile has no other");

        // Opening the same database again must not migrate twice or add a second default.
        pool.close().await;
        let pool = init_db(path.clone()).await.unwrap();
        assert_eq!(list_profiles(&pool).await.unwrap().len(), 1);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_chat_keeps_the_folder_its_project_had_when_it_was_created() {
        let temp = Temp::new();
        let path = temp.join("claude.db");
        let pool = init_db(path.clone()).await.unwrap();
        let profile = &list_profiles(&pool).await.unwrap()[0].id;
        let project = create_project(&pool, profile, "P".to_string()).await.unwrap();
        let folder = |folder: &str| ProjectSettings {
            folder: Some(folder.to_string()),
            ..Default::default()
        };

        let before = create_chat(&pool, profile, Some(project.id.clone())).await.unwrap();
        update_project_settings(&pool, &project.id, folder("/a")).await.unwrap();
        let in_a = create_chat(&pool, profile, Some(project.id.clone())).await.unwrap();
        update_project_settings(&pool, &project.id, folder("/b")).await.unwrap();
        let loose = create_chat(&pool, profile, None).await.unwrap();

        // Read back from the table: a chat's session lives under its folder, so it must not move.
        assert_eq!(get_chat(&pool, &before.id).await.unwrap().cwd, None);
        assert_eq!(get_chat(&pool, &in_a.id).await.unwrap().cwd.as_deref(), Some("/a"));
        assert_eq!(get_chat(&pool, &loose.id).await.unwrap().cwd, None);

        let chat = get_chat(&pool, &in_a.id).await.unwrap();
        assert_eq!(chat.permission_mode, "manual", "a new chat asks before risky tools");
        set_chat_permission_mode(&pool, &chat.id, "plan").await.unwrap();
        assert_eq!(get_chat(&pool, &chat.id).await.unwrap().permission_mode, "plan");

        let mut message = Message::new_assistant(chat.id.clone(), "done".to_string());
        message.blocks = Some(r#"[{"type":"text","text":"done"}]"#.to_string());
        create_message(&pool, message.clone()).await.unwrap();
        assert_eq!(list_messages(&pool, &chat.id).await.unwrap()[0].blocks, message.blocks);

        pool.close().await;
    }

    #[tokio::test]
    async fn default_profile_adopts_chats_from_before_profiles_existed() {
        let temp = Temp::new();
        let path = temp.join("claude.db");
        let legacy = SqlitePool::connect(&format!("sqlite:{}?mode=rwc", path.display()))
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE projects (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, settings_json TEXT NOT NULL DEFAULT '{}', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE chats (id TEXT PRIMARY KEY NOT NULL, project_id TEXT REFERENCES projects(id) ON DELETE CASCADE, title TEXT NOT NULL DEFAULT 'New Chat', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO chats (id, title, created_at, updated_at) VALUES ('old', 'Old chat', 't', 't');
             CREATE TABLE messages (id TEXT PRIMARY KEY NOT NULL, chat_id TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE, role TEXT NOT NULL CHECK(role IN ('user', 'assistant')), content TEXT NOT NULL, images TEXT, documents TEXT, model TEXT, extended_thinking INTEGER DEFAULT 0, created_at TEXT NOT NULL);
             INSERT INTO messages (id, chat_id, role, content, extended_thinking, created_at) VALUES ('m1', 'old', 'user', 'hi', 1, 't');",
        )
        .execute(&legacy)
        .await
        .unwrap();
        legacy.close().await;

        let pool = init_db(path.clone()).await.unwrap();
        let default = &list_profiles(&pool).await.unwrap()[0];
        assert_eq!(default.name, "Default");
        let chats = list_chats(&pool, &default.id, None).await.unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].id, "old");
        assert_eq!(chats[0].cwd, None, "an old chat stays text only");
        assert_eq!(chats[0].permission_mode, "manual");

        // The old table keeps its unused `extended_thinking` column.
        let messages = list_messages(&pool, "old").await.unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].content, "hi");
        create_message(&pool, Message::new_assistant("old".to_string(), "hey".to_string())).await.unwrap();
        assert_eq!(list_messages(&pool, "old").await.unwrap().len(), 2);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_deleted_chat_is_named_as_such_not_as_a_database_error() {
        let temp = Temp::new();
        let pool = init_db(temp.join("claude.db")).await.unwrap();
        let profile = list_profiles(&pool).await.unwrap().remove(0).id;
        let project = create_project(&pool, &profile, "P".to_string()).await.unwrap();
        let chat = create_chat(&pool, &profile, Some(project.id.clone())).await.unwrap().id;
        // As a turn does that ends after its chat went with its project.
        delete_project(&pool, &project.id).await.unwrap();

        let saved = create_message(&pool, Message::new_assistant(chat.clone(), "late".to_string())).await;
        assert_eq!(saved.unwrap_err().to_string(), CHAT_DELETED);
        assert_eq!(chat_profile_id(&pool, &chat).await.unwrap_err().to_string(), CHAT_DELETED);

        // Any other failed save keeps the database's own words.
        let kept = create_chat(&pool, &profile, None).await.unwrap().id;
        let mut twice = Message::new_assistant(kept, "hi".to_string());
        create_message(&pool, twice.clone()).await.unwrap();
        twice.content = "again".to_string();
        assert_ne!(create_message(&pool, twice).await.unwrap_err().to_string(), CHAT_DELETED);
        pool.close().await;
    }

    #[tokio::test]
    async fn a_deleted_project_is_named_as_such_not_as_a_database_error() {
        let temp = Temp::new();
        let pool = init_db(temp.join("claude.db")).await.unwrap();
        let profile = list_profiles(&pool).await.unwrap().remove(0).id;
        let project = create_project(&pool, &profile, "P".to_string()).await.unwrap().id;
        let chat = create_chat(&pool, &profile, Some(project.clone())).await.unwrap().id;
        delete_project(&pool, &project).await.unwrap();

        let said = |e: anyhow::Error| e.to_string();
        assert_eq!(said(project_profile_id(&pool, &project).await.unwrap_err()), PROJECT_DELETED);
        assert_eq!(said(get_project(&pool, &project).await.unwrap_err()), PROJECT_DELETED);
        assert_eq!(said(create_chat(&pool, &profile, Some(project)).await.unwrap_err()), PROJECT_DELETED);
        assert_eq!(said(get_chat(&pool, &chat).await.unwrap_err()), CHAT_DELETED);
        pool.close().await;
    }
}
