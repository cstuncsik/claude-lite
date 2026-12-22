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
    // Databases from before profiles lack the column, and SQLite has no ADD COLUMN IF NOT EXISTS.
    for table in ["projects", "chats"] {
        let columns: i64 = sqlx::query_scalar(&format!(
            "SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = 'profile_id'"
        ))
        .fetch_one(pool)
        .await?;
        if columns == 0 {
            sqlx::query(&format!(
                "ALTER TABLE {table} ADD COLUMN profile_id TEXT REFERENCES profiles(id) ON DELETE CASCADE"
            ))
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

/// The profile the app was last switched to, which is the one to open with.
pub async fn last_used_profile_id(pool: &SqlitePool) -> Result<String> {
    let id = sqlx::query_scalar("SELECT id FROM profiles ORDER BY last_used_at DESC LIMIT 1")
        .fetch_one(pool)
        .await?;

    Ok(id)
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

pub async fn get_project(pool: &SqlitePool, project_id: &str) -> Result<Project> {
    let project = sqlx::query_as::<_, Project>(
        "SELECT id, name, settings_json, created_at, updated_at FROM projects WHERE id = ?",
    )
    .bind(project_id)
    .fetch_one(pool)
    .await?;

    Ok(project)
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

    sqlx::query(
        "INSERT INTO chats (id, profile_id, project_id, title, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(profile_id)
    .bind(&project_id)
    .bind(&title)
    .bind(&now)
    .bind(&now)
    .execute(pool)
    .await?;

    Ok(Chat {
        id,
        project_id,
        title,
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
            "SELECT id, project_id, title, created_at, updated_at FROM chats WHERE project_id = ? ORDER BY updated_at DESC",
        )
        .bind(pid)
        .fetch_all(pool)
        .await?
    } else {
        sqlx::query_as::<_, Chat>(
            "SELECT id, project_id, title, created_at, updated_at FROM chats WHERE project_id IS NULL AND profile_id = ? ORDER BY updated_at DESC",
        )
        .bind(profile_id)
        .fetch_all(pool)
        .await?
    };

    Ok(chats)
}

pub async fn get_chat(pool: &SqlitePool, chat_id: &str) -> Result<Chat> {
    let chat = sqlx::query_as::<_, Chat>(
        "SELECT id, project_id, title, created_at, updated_at FROM chats WHERE id = ?",
    )
    .bind(chat_id)
    .fetch_one(pool)
    .await?;

    Ok(chat)
}

/// The profile a chat belongs to: its CLI session lives in that profile's config dir.
pub async fn chat_profile_id(pool: &SqlitePool, chat_id: &str) -> Result<String> {
    let id = sqlx::query_scalar("SELECT profile_id FROM chats WHERE id = ?")
        .bind(chat_id)
        .fetch_one(pool)
        .await?;

    Ok(id)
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
        "INSERT INTO messages (id, chat_id, role, content, images, documents, model, extended_thinking, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&message.id)
    .bind(&message.chat_id)
    .bind(&message.role)
    .bind(&message.content)
    .bind(&message.images)
    .bind(&message.documents)
    .bind(&message.model)
    .bind(&message.extended_thinking)
    .bind(&message.created_at)
    .execute(pool)
    .await?;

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
        "SELECT id, chat_id, role, content, images, documents, model, extended_thinking, created_at FROM messages WHERE chat_id = ? ORDER BY created_at ASC",
    )
    .bind(chat_id)
    .fetch_all(pool)
    .await?;

    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db() -> PathBuf {
        std::env::temp_dir().join(format!("claude-lite-test-{}.db", uuid::Uuid::new_v4()))
    }

    #[tokio::test]
    async fn profiles_scope_projects_and_chats_and_cascade_on_delete() {
        let path = temp_db();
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

        touch_profile(&pool, &work).await.unwrap();
        assert_eq!(last_used_profile_id(&pool).await.unwrap(), work);
        assert!(touch_profile(&pool, "nope").await.is_err());

        delete_profile(&pool, &work).await.unwrap();
        assert!(get_chat(&pool, &work_chat.id).await.is_err(), "chats go with their profile");
        assert!(get_chat(&pool, &home_chat.id).await.is_ok());

        // Opening the same database again must not migrate twice or add a second default.
        pool.close().await;
        let pool = init_db(path.clone()).await.unwrap();
        assert_eq!(list_profiles(&pool).await.unwrap().len(), 1);
        pool.close().await;
        std::fs::remove_file(path).ok();
    }

    #[tokio::test]
    async fn default_profile_adopts_chats_from_before_profiles_existed() {
        let path = temp_db();
        let legacy = SqlitePool::connect(&format!("sqlite:{}?mode=rwc", path.display()))
            .await
            .unwrap();
        sqlx::raw_sql(
            "CREATE TABLE projects (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, settings_json TEXT NOT NULL DEFAULT '{}', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             CREATE TABLE chats (id TEXT PRIMARY KEY NOT NULL, project_id TEXT REFERENCES projects(id) ON DELETE CASCADE, title TEXT NOT NULL DEFAULT 'New Chat', created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
             INSERT INTO chats (id, title, created_at, updated_at) VALUES ('old', 'Old chat', 't', 't');",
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
        pool.close().await;
        std::fs::remove_file(path).ok();
    }
}
