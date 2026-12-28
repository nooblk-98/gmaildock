use std::sync::Mutex;

use tauri::AppHandle;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::window;

/// Why the global shortcut could not be registered, shown in the tray's shortcut menu.
static SHORTCUT_ERROR: Mutex<Option<String>> = Mutex::new(None);

pub fn set_shortcut_error(app: &AppHandle, error: Option<String>) {
    *SHORTCUT_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = error;
    crate::tray::refresh(app);
}

pub fn shortcut_error() -> Option<String> {
    SHORTCUT_ERROR
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

pub fn apply(app: &AppHandle, previous: Option<&str>, next: Option<&str>) -> Result<(), String> {
    if previous == next {
        return Ok(());
    }

    match register(app, next) {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Err(restore_error) = register(app, previous) {
                set_shortcut_error(app, Some(restore_error));
            }
            Err(error)
        }
    }
}

pub fn register(app: &AppHandle, shortcut: Option<&str>) -> Result<(), String> {
    let manager = app.global_shortcut();
    manager
        .unregister_all()
        .map_err(|error| error.to_string())?;

    let Some(shortcut) = shortcut.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(());
    };

    manager
        .on_shortcut(shortcut, |app, _, event| {
            if event.state() == ShortcutState::Pressed {
                window::toggle_window(app);
            }
        })
        .map_err(|error| format!("{shortcut} is not available: {error}"))
}
