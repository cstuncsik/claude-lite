//! What the tests share: a temp dir that is removed after a failed test too, and an app state
//! on a new database in one.

use crate::db;
use crate::state::AppState;
use std::path::{Path, PathBuf};

/// A temp dir of its own for one test. Removed when dropped.
pub struct Temp(PathBuf);

impl Temp {
    pub fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("claude-lite-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl std::ops::Deref for Temp {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// An app state on a new database, which has the one profile every database starts with.
pub async fn state() -> (AppState, Temp) {
    let temp = Temp::new();
    let pool = db::init_db(temp.join("claude.db")).await.unwrap();
    (AppState::new(pool, temp.join("profiles")), temp)
}
