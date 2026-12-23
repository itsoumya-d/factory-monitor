use std::fmt;
use std::path::PathBuf;

use serde_json::Value;

use crate::twin::{Twin, TwinError};

/// Keeps one site in a JSON file, so that the web app and Claude work on the same
/// one. Every call reads the file first and writes it back when something changed.
///
/// There is no lock between two programs: if both write in the same instant, the
/// later one wins.
#[derive(Debug)]
pub struct Store {
    path: Option<PathBuf>,
    site: Option<Twin>,
    /// The file as we last read or wrote it.
    seen: Option<String>,
}

#[derive(Debug)]
pub enum StoreError {
    Twin(TwinError),
    File(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Twin(e) => e.fmt(f),
            Self::File(e) => write!(f, "The site file can't be used. {e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl Store {
    /// `None` keeps the site in memory only.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            site: None,
            seen: None,
        }
    }

    fn load(&mut self) -> Result<(), StoreError> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(StoreError::File(e.to_string())),
        };
        if self.seen.as_deref() != Some(&text) {
            let site = serde_json::from_str(&text).map_err(|e| StoreError::File(e.to_string()))?;
            self.site = Some(site);
            self.seen = Some(text);
        }
        Ok(())
    }

    fn save(&mut self) -> Result<(), StoreError> {
        let (Some(path), Some(site)) = (&self.path, &self.site) else {
            return Ok(());
        };
        let file = |e: String| StoreError::File(e);
        let text = serde_json::to_string(site).map_err(|e| file(e.to_string()))?;
        if self.seen.as_deref() == Some(&text) {
            return Ok(());
        }
        // Write beside it and swap, so that a crash can't leave half a file.
        let draft = path.with_extension("tmp");
        std::fs::write(&draft, &text).map_err(|e| file(e.to_string()))?;
        std::fs::rename(&draft, path).map_err(|e| file(e.to_string()))?;
        self.seen = Some(text);
        Ok(())
    }

    /// See [`Twin::call`].
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, StoreError> {
        self.load()?;
        let out = Twin::call(&mut self.site, method, params).map_err(StoreError::Twin)?;
        self.save()?;
        Ok(out)
    }
}
