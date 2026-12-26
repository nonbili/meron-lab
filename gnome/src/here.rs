//! Settings of this app on this computer alone, in a file of their own: read
//! before the window is there, so a dark window never flashes light, and
//! never synced.

use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;

/// "light" or "dark"; anything else follows the system.
pub const COLORS: &str = "color_scheme";
/// Whether the app goes on without its window; unless chosen, only where a tray
/// shows it (see `Window::keeps_running`).
pub const BACKGROUND: &str = "run_in_background";
/// Whether the tray icon is in the panel's color; yes, unless turned off.
pub const MONOCHROME_TRAY: &str = "monochrome_tray_icon";
/// Whether to look for new releases; yes, unless turned off.
pub const UPDATE_CHECKS: &str = "auto_update_check";
/// The release whose banner was dismissed.
pub const DISMISSED_UPDATE: &str = "dismissed_update_version";

pub struct Here {
    path: PathBuf,
    values: RefCell<Value>,
}

impl Here {
    pub fn load(path: PathBuf) -> Here {
        let values = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}));
        Here {
            path,
            values: RefCell::new(values),
        }
    }

    pub fn get(&self, key: &str) -> Value {
        self.values.borrow()[key].clone()
    }

    /// Keeps `value` for as long as the app runs, even when it can't be
    /// written.
    pub fn set(&self, key: &str, value: Value) -> std::io::Result<()> {
        self.values.borrow_mut()[key] = value;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self
            .path
            .with_extension(format!("json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, self.values.borrow().to_string())?;
        std::fs::rename(&tmp, &self.path)
    }
}

/// Light, dark, or as the system has it.
pub fn color_scheme(value: &Value) -> adw::ColorScheme {
    match value.as_str() {
        Some("light") => adw::ColorScheme::ForceLight,
        Some("dark") => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_outlast_the_app() {
        let dir = std::env::temp_dir().join(format!("meron-gnome-here-{}", std::process::id()));
        let path = dir.join("settings.json");
        let here = Here::load(path.clone());
        assert_eq!(here.get(COLORS), Value::Null);
        here.set(COLORS, json!("dark")).unwrap();
        here.set(BACKGROUND, json!(true)).unwrap();
        let again = Here::load(path.clone());
        assert_eq!(again.get(COLORS), "dark");
        assert_eq!(again.get(BACKGROUND), true);
        std::fs::write(&path, "[1]").unwrap();
        assert_eq!(Here::load(path).get(COLORS), Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
