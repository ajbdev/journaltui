//! `config.toml` read/write.
//!
//! Location: `$XDG_CONFIG_HOME/journaltui/config.toml`, falling back to
//! `$HOME/.config/journaltui/config.toml` on Linux/WSL and the platform
//! equivalent elsewhere (via `dirs::config_dir()`). Schema is the minimum
//! from `SPEC.md §2` — just `last_path`. Writes are atomic (tmp + rename)
//! so a crash mid-write never leaves a half-written file.
//!
//! Path resolution is split from file I/O: `load_from` / `save_to` operate
//! on a concrete path, which keeps the module testable without touching
//! the real user config dir.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Config {
    /// Last journal opened. Absent on a fresh install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_path: Option<PathBuf>,
}

impl Config {
    /// Read config from a concrete path. A missing file yields a default
    /// (empty) config — that's not an error.
    pub fn load_from(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(s) => toml::from_str(&s)
                .with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Atomic write: serialize → write tmp → rename. Creates the parent
    /// directory if needed.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .with_context(|| format!("creating {}", parent.display()))?;
            }
        }
        let text = toml::to_string_pretty(self).context("serializing config")?;
        let tmp = {
            let mut os = path.as_os_str().to_os_string();
            os.push(".tmp");
            PathBuf::from(os)
        };
        fs::write(&tmp, text)
            .with_context(|| format!("writing {}", tmp.display()))?;
        fs::rename(&tmp, path)
            .with_context(|| format!("rename {} → {}", tmp.display(), path.display()))?;
        Ok(())
    }

    /// Convenience: load from the default config path.
    pub fn load() -> Result<Self> {
        Self::load_from(&default_path()?)
    }

    /// Convenience: save to the default config path.
    pub fn save(&self) -> Result<()> {
        self.save_to(&default_path()?)
    }
}

/// Resolve `~/.config/journaltui/config.toml` (or the platform equivalent).
pub fn default_path() -> Result<PathBuf> {
    let dir = dirs::config_dir()
        .ok_or_else(|| anyhow!("could not locate a config directory"))?;
    Ok(dir.join("journaltui").join("config.toml"))
}

/// Resolve `~/journal/journal.md`. Used as the zero-config fallback when
/// the config file has no `last_path`.
pub fn default_journal_path() -> Result<PathBuf> {
    let home = dirs::home_dir().ok_or_else(|| anyhow!("could not locate a home directory"))?;
    Ok(home.join("journal").join("journal.md"))
}

/// Record `path` as the most recently opened journal. Best-effort — a
/// failure to persist this is a minor annoyance, not a fatal error.
pub fn record_last_path(path: &Path) {
    let Ok(cfg_path) = default_path() else {
        return;
    };
    let mut cfg = Config::load_from(&cfg_path).unwrap_or_default();
    cfg.last_path = Some(path.to_path_buf());
    let _ = cfg.save_to(&cfg_path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use tempfile::tempdir;

    #[test]
    fn missing_file_yields_default() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let cfg = Config::load_from(&path).unwrap();
        assert_eq!(cfg, Config::default());
    }

    #[test]
    fn save_then_load_roundtrips() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let cfg = Config {
            last_path: Some(PathBuf::from("/home/me/journal/journal.md")),
        };
        cfg.save_to(&path).unwrap();
        let loaded = Config::load_from(&path).unwrap();
        assert_eq!(loaded, cfg);
    }

    #[test]
    fn save_creates_nested_parent_dirs() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("a").join("b").join("config.toml");
        Config::default().save_to(&path).unwrap();
        assert!(path.exists());
    }

    #[test]
    fn empty_config_serializes_without_last_path_field() {
        // The default form should be minimal so an untouched config file
        // stays tidy and forward-compatible.
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(
            !text.contains("last_path"),
            "empty config should not write last_path, got {text:?}"
        );
    }
}
