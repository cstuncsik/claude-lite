use chrono::Utc;
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

/// A persona: its own account, CLI config dir, projects and chats.
#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Profile {
    pub id: String,
    pub name: String,
    /// "subscription" or "api_key" (enforced by the table's CHECK constraint).
    pub auth_kind: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub settings_json: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectSettings {
    #[serde(default = "default_model")]
    pub model: String,
    #[serde(default)]
    pub system_prompt: Option<String>,
    /// Where the project's chats run the CLI. Chats copy it when they are created.
    #[serde(default)]
    pub folder: Option<String>,
}

fn default_model() -> String {
    "sonnet".to_string()
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            model: default_model(),
            system_prompt: None,
            folder: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Chat {
    pub id: String,
    pub project_id: Option<String>,
    pub title: String,
    /// The CLI's working directory. None: a text-only chat, run from the profile's config dir.
    /// Fixed for the chat's life, because the CLI stores its session per working directory.
    pub cwd: Option<String>,
    /// One of `engine::PERMISSION_MODES`.
    pub permission_mode: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, FromRow)]
pub struct Message {
    pub id: String,
    pub chat_id: String,
    pub role: String,
    pub content: String,
    pub images: Option<String>,
    pub documents: Option<String>,
    pub model: Option<String>,
    /// JSON list of `engine::Block`, set when the turn has a tool call or thinking.
    /// `content` is its text alone.
    pub blocks: Option<String>,
    pub created_at: String,
}

impl Message {
    pub fn new_user(chat_id: String, content: String) -> Self {
        let now = Utc::now().to_rfc3339();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            chat_id,
            role: "user".to_string(),
            content,
            images: None,
            documents: None,
            model: None,
            blocks: None,
            created_at: now,
        }
    }

    pub fn new_assistant(chat_id: String, content: String) -> Self {
        let now = Utc::now().to_rfc3339();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            chat_id,
            role: "assistant".to_string(),
            content,
            images: None,
            documents: None,
            model: None,
            blocks: None,
            created_at: now,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_settings_applies_all_defaults_from_empty_json() {
        let s: ProjectSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.model, "sonnet");
        assert!(s.system_prompt.is_none());
        assert!(s.folder.is_none());
    }

    #[test]
    fn project_settings_partial_json_fills_remaining_defaults() {
        let s: ProjectSettings = serde_json::from_str(r#"{"system_prompt":"Be brief"}"#).unwrap();
        assert_eq!(s.model, "sonnet");
        assert_eq!(s.system_prompt.as_deref(), Some("Be brief"));
        assert!(s.folder.is_none());
    }

    #[test]
    fn project_settings_default_impl_matches_expected() {
        let s = ProjectSettings::default();
        assert_eq!(s.model, "sonnet");
        assert!(s.system_prompt.is_none());
        assert!(s.folder.is_none());
    }

    #[test]
    fn project_settings_ignores_legacy_keys() {
        let s: ProjectSettings = serde_json::from_str(
            r#"{"model":"custom","max_tokens":100,"temperature":0.5,"folder":"/a"}"#,
        )
        .unwrap();
        assert_eq!(s.model, "custom");
        assert_eq!(s.folder.as_deref(), Some("/a"));
        assert!(!serde_json::to_string(&s).unwrap().contains("max_tokens"));
    }
}
