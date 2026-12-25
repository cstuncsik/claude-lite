use crate::db;
use crate::engine;
use crate::error::{AppError, Result};
use sqlx::SqlitePool;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tokio::sync::mpsc;

pub struct AppState {
    pub db: SqlitePool,
    /// Each profile's CLI config dir is `profiles_dir/<profile id>`.
    pub profiles_dir: PathBuf,
    /// Chat id -> the profile its turn runs as, and where to send the user's answer to a
    /// permission prompt, while the turn runs.
    pub answers: Mutex<HashMap<String, (String, mpsc::UnboundedSender<(String, bool)>)>>,
    /// Held for a whole profile delete, so two deletes cannot each count on the other's profile
    /// being the one that remains, and while a window opens, so none opens on a profile that is
    /// being deleted.
    pub deleting: tokio::sync::Mutex<()>,
    /// The profile id of every CLI run a window has going: a turn, a title, a login. A delete
    /// waits for its profile's to end before it removes the config dir they work in.
    pub running: Mutex<Vec<String>>,
}

/// Counts as a CLI run of its profile until dropped.
pub struct Running<'a>(&'a AppState, String);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut running = self.0.running.lock().unwrap();
        if let Some(i) = running.iter().position(|id| *id == self.1) {
            running.swap_remove(i);
        }
    }
}

/// Where an API key profile's key lives in the OS keychain.
// ponytail: on Linux this needs a running Secret Service (GNOME Keyring, KWallet).
pub fn api_key_entry(profile_id: &str) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("com.csaba.claude-lite", profile_id)?)
}

impl AppState {
    pub fn new(db: SqlitePool, profiles_dir: PathBuf) -> Self {
        AppState {
            db,
            profiles_dir,
            answers: Default::default(),
            deleting: Default::default(),
            running: Default::default(),
        }
    }

    pub fn run_as(&self, profile_id: &str) -> Running<'_> {
        self.running.lock().unwrap().push(profile_id.to_string());
        Running(self, profile_id.to_string())
    }

    pub fn is_running(&self, profile_id: &str) -> bool {
        self.running.lock().unwrap().iter().any(|id| id == profile_id)
    }

    /// The app data dir: the database and every profile's config dir.
    pub fn data_dir(&self) -> &Path {
        self.profiles_dir.parent().expect("profiles_dir is <app data dir>/profiles")
    }

    pub fn config_dir(&self, profile_id: &str) -> PathBuf {
        self.profiles_dir.join(profile_id)
    }

    /// What the engine needs to run as a stored profile. An API key profile without a key is
    /// an error: it must never fall through to some other credential.
    pub async fn engine_profile(&self, profile_id: &str) -> Result<engine::Profile> {
        let profile = db::get_profile(&self.db, profile_id).await?;
        let api_key = if profile.auth_kind == "api_key" {
            match api_key_entry(profile_id)?.get_password() {
                Ok(key) => Some(key),
                Err(keyring::Error::NoEntry) => {
                    return Err(AppError {
                        message: format!("No API key set for profile \"{}\"", profile.name),
                    })
                }
                Err(e) => return Err(e.into()),
            }
        } else {
            None
        };
        Ok(engine::Profile {
            config_dir: self.config_dir(profile_id),
            api_key,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_profile_is_running_until_the_last_of_its_runs_has_ended() {
        let (state, _temp) = crate::testing::state().await;
        let (turn, title) = (state.run_as("work"), state.run_as("work"));
        let other = state.run_as("home");

        drop(turn);
        assert!(state.is_running("work"));
        drop(title);
        assert!(!state.is_running("work"));
        assert!(state.is_running("home"));
        drop(other);
        assert!(state.running.lock().unwrap().is_empty());
    }

    /// Writes to the real OS keychain: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn api_key_round_trips_through_the_os_keychain() {
        let entry = api_key_entry(&format!("test-{}", uuid::Uuid::new_v4())).unwrap();
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
        entry.set_password("sk-test").unwrap();
        assert_eq!(entry.get_password().unwrap(), "sk-test");
        entry.delete_credential().unwrap();
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
}
