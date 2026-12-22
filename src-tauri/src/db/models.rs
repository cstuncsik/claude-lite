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
    #[serde(default = "default_max_tokens")]
    pub max_tokens: u32,
    #[serde(default = "default_temperature")]
    pub temperature: f32,
    /// Where the project's chats run the CLI. Chats copy it when they are created.
    #[serde(default)]
    pub folder: Option<String>,
}

fn default_model() -> String {
    "sonnet".to_string()
}

fn default_max_tokens() -> u32 {
    4096
}

fn default_temperature() -> f32 {
    1.0
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            model: default_model(),
            system_prompt: None,
            max_tokens: default_max_tokens(),
            temperature: default_temperature(),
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
    pub extended_thinking: Option<i32>,
    /// JSON list of `engine::Block`, set when the turn used tools. `content` is its text alone.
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
            extended_thinking: None,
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
            extended_thinking: None,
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
        assert_eq!(s.max_tokens, 4096);
        assert_eq!(s.temperature, 1.0);
        assert!(s.system_prompt.is_none());
    }

    #[test]
    fn project_settings_partial_json_fills_remaining_defaults() {
        let s: ProjectSettings =
            serde_json::from_str(r#"{"model":"custom","max_tokens":100}"#).unwrap();
        assert_eq!(s.model, "custom");
        assert_eq!(s.max_tokens, 100);
        assert_eq!(s.temperature, 1.0);
    }

    #[test]
    fn project_settings_default_impl_matches_expected() {
        let s = ProjectSettings::default();
        assert_eq!(s.model, "sonnet");
        assert_eq!(s.max_tokens, 4096);
        assert_eq!(s.temperature, 1.0);
        assert!(s.system_prompt.is_none());
    }
}
