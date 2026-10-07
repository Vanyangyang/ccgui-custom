//! A local preference, never a device grant or a service/model launcher.
use serde_json::Value;
use std::path::{Path, PathBuf};

const FIELD: &str = "spellcastConnectionEnabled";
const GENERATION: &str = "spellcastConnectionGeneration";

// Persisted alongside the preference so close/reopen cannot revive work that
// was already queued. This is public correlation, never an authorization token.
pub(crate) fn preserve_generation(path: &Path, next: &mut Value) -> Result<(), ()> {
    let previous = document(path)?;
    let before = previous.get(FIELD).and_then(Value::as_bool);
    let after = next.get(FIELD).and_then(Value::as_bool);
    next[GENERATION] = if before != after {
        Value::String(uuid::Uuid::new_v4().to_string())
    } else {
        previous.get(GENERATION).cloned().unwrap_or(Value::Null)
    };
    Ok(())
}

pub(super) enum ConnectionPolicy {
    Persistent { path: PathBuf, legacy: Option<bool> },
    Fixed(bool),
}

fn document(path: &Path) -> Result<Value, ()> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(serde_json::json!({}))
        }
        Err(_) => return Err(()),
    };
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    let value: Value = serde_json::from_str(&text).map_err(|_| ())?;
    if !value.is_object() {
        return Err(());
    }
    Ok(value)
}

pub(crate) fn saved(path: &Path) -> Result<Option<bool>, ()> {
    match document(path)?.get(FIELD) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(enabled)) => Ok(Some(*enabled)),
        _ => Err(()),
    }
}

impl ConnectionPolicy {
    pub fn generation(&self) -> Result<String, ()> {
        match self {
            Self::Fixed(_) => Ok(String::new()),
            Self::Persistent { path, .. } => match document(path)?.get(GENERATION) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(value)) => Ok(value.clone()),
                _ => Err(()),
            },
        }
    }
    pub fn migrate_legacy(&self) -> Result<(), ()> {
        if let Self::Persistent {
            path,
            legacy: Some(enabled),
        } = self
        {
            let _guard = crate::settings::settings_write_lock();
            if saved(path)?.is_none() {
                let mut value = document(path)?;
                value[FIELD] = Value::Bool(*enabled);
                preserve_generation(path, &mut value)?;
                crate::settings::atomic_write(
                    path,
                    &serde_json::to_string_pretty(&value).map_err(|_| ())?,
                )
                .map_err(|_| ())?;
            }
        }
        Ok(())
    }

    pub fn production() -> Self {
        // The old env was exactly "1" = on; any explicit other value was off.
        // A durable user choice always wins, including false against env=1.
        let legacy = match std::env::var("CCGUI_SPELLCAST_WORKBENCH") {
            Ok(value) => Some(value == "1"),
            Err(std::env::VarError::NotPresent) => None,
            Err(_) => Some(false),
        };
        Self::Persistent {
            path: crate::paths::settings_path(),
            legacy,
        }
    }

    pub fn choice(&self) -> Result<(bool, bool), ()> {
        match self {
            Self::Persistent { path, legacy } => {
                let stored = saved(path)?;
                Ok((
                    stored.or(*legacy).unwrap_or(true),
                    stored.is_none() && *legacy == Some(false),
                ))
            }
            Self::Fixed(enabled) => Ok((*enabled, false)),
        }
    }

    pub fn set<F: Fn() -> bool>(
        &self,
        enabled: bool,
        authorization: F,
    ) -> Result<(), &'static str> {
        let Self::Persistent { path, .. } = self else {
            return Err("storage_unavailable");
        };
        let _guard = crate::settings::settings_write_lock();
        let mut value = document(path).map_err(|_| "invalid_config")?;
        saved(path).map_err(|_| "invalid_config")?;
        if !authorization() {
            return Err("device_unauthorized");
        }
        value[FIELD] = Value::Bool(enabled);
        preserve_generation(path, &mut value).map_err(|_| "invalid_config")?;
        let text = serde_json::to_string_pretty(&value).map_err(|_| "invalid_config")?;
        // Only this field changes: no pairing-key generation, proxy application,
        // credential creation, or unrelated settings normalization.
        crate::settings::atomic_write(path, &text).map_err(|_| "storage_unavailable")
    }
}
