//! The tray icon and its menu, which is where every GmailDock setting lives.
//!
//! The menu is rebuilt from the current settings and update state whenever either changes,
//! so its checkmarks and update items never go stale.

use std::fs;

use tauri::{
    image::Image,
    menu::{CheckMenuItemBuilder, Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Manager, Wry,
};
use tauri_plugin_notification::NotificationExt;

use crate::{
    settings::{self, AppSettings, SettingsStore},
    updater, window,
};

pub const TRAY_ID: &str = "gmaildock";
const REPOSITORY_URL: &str = "https://github.com/nooblk-98/gmaildock";

const PREFERENCE_PREFIX: &str = "pref:";
const ZOOM_PREFIX: &str = "zoom:";
const SHORTCUT_PREFIX: &str = "shortcut:";

/// On/off settings shown as checkboxes under Preferences, in menu order.
const PREFERENCES: [Preference; 7] = [
    Preference {
        key: "startAtLogin",
        label: "Start at login",
        field: |s| &mut s.start_at_login,
    },
    Preference {
        key: "startMinimized",
        label: "Start minimized to the tray",
        field: |s| &mut s.start_minimized,
    },
    Preference {
        key: "closeToTray",
        label: "Keep running in the tray when closed",
        field: |s| &mut s.close_to_tray,
    },
    Preference {
        key: "notifications",
        label: "New mail notifications",
        field: |s| &mut s.notifications,
    },
    Preference {
        key: "openExternalInBrowser",
        label: "Open links outside Gmail in my browser",
        field: |s| &mut s.open_external_in_browser,
    },
    Preference {
        key: "autoCheckUpdates",
        label: "Check for updates automatically",
        field: |s| &mut s.auto_check_updates,
    },
    Preference {
        key: "monochromeTrayIcon",
        label: "Monochrome tray icon",
        field: |s| &mut s.monochrome_tray_icon,
    },
];

const ZOOM_LEVELS: [f64; 8] = [0.5, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 2.0];

/// Global shortcuts offered under Shortcut. The first one is the default.
const SHORTCUTS: [&str; 3] = [
    settings::DEFAULT_SHORTCUT,
    "CommandOrControl+Alt+G",
    "CommandOrControl+Shift+M",
];

struct Preference {
    key: &'static str,
    label: &'static str,
    field: fn(&mut AppSettings) -> &mut bool,
}

fn same_zoom(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.001
}

/// Turns an accelerator such as `CommandOrControl+Shift+G` into what the keyboard shows.
fn shortcut_label(accelerator: &str) -> String {
    let (control, alt) = if cfg!(target_os = "macos") {
        ("Cmd", "Option")
    } else {
        ("Ctrl", "Alt")
    };
    accelerator
        .split('+')
        .map(|part| match part {
            "CommandOrControl" | "CmdOrCtrl" => control,
            "Alt" | "Option" => alt,
            other => other,
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The tray icon for the current setting: the app icon, or a one-colour "M" that follows the
/// taskbar theme (white on a dark taskbar, black on a light one; a template image on macOS).
fn tray_icon(app: &AppHandle, monochrome: bool) -> tauri::Result<Image<'static>> {
    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| std::io::Error::other("GmailDock icon is missing"))?
        .to_owned();
    if !monochrome {
        return Ok(icon);
    }
    let light = !cfg!(target_os = "macos") && !taskbar_is_light(app);
    let (pixels, size) = monochrome_pixels(icon.rgba(), icon.width(), icon.height(), light);
    Ok(Image::new_owned(pixels, size, size))
}

#[cfg(windows)]
fn taskbar_is_light(_app: &AppHandle) -> bool {
    // The taskbar has its own light/dark setting, separate from apps. Windows 10 and 11
    // default to a dark taskbar, so a missing value means dark.
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|value| value != 0)
}

#[cfg(not(windows))]
fn taskbar_is_light(app: &AppHandle) -> bool {
    app.get_webview_window(window::LABEL)
        .and_then(|window| window.theme().ok())
        .is_some_and(|theme| theme == tauri::Theme::Light)
}

/// Keeps only the coloured "M" of the app icon (and the bar under it), drops the white tile and
/// its grey outline, paints what is left white or black, and crops it to a square so it fills
/// the tray slot like other tray icons. Returns RGBA pixels and the side length.
fn monochrome_pixels(rgba: &[u8], width: u32, height: u32, light: bool) -> (Vec<u8>, u32) {
    let (width, height) = (width as usize, height as usize);
    let value = if light { 255 } else { 0 };
    // Saturation tells the coloured glyph from the white/grey tile; anti-aliased edges, which
    // blend into white, fade out between the two thresholds instead of stepping.
    let pixels = rgba.as_chunks::<4>().0;
    let mut alpha: Vec<u8> = pixels
        .iter()
        .map(|pixel| {
            let max = u32::from(pixel[0].max(pixel[1]).max(pixel[2]));
            let min = u32::from(pixel[0].min(pixel[1]).min(pixel[2]));
            let saturation = ((max - min) * 255).checked_div(max).unwrap_or(0);
            let coverage = (saturation.saturating_sub(64) * 255 / 64).min(255);
            (u32::from(pixel[3]) * coverage / 255) as u8
        })
        .collect();
    if alpha.iter().all(|&a| a == 0) {
        // Nothing coloured to keep: use the icon's own shape.
        alpha = pixels.iter().map(|pixel| pixel[3]).collect();
    }

    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for y in 0..height {
        for x in 0..width {
            if alpha[y * width + x] > 0 {
                (left, top) = (left.min(x), top.min(y));
                (right, bottom) = (right.max(x), bottom.max(y));
            }
        }
    }
    if left > right {
        // A fully transparent icon: nothing to draw.
        (left, top, right, bottom) = (0, 0, width.max(1) - 1, height.max(1) - 1);
    }

    let (glyph_width, glyph_height) = (right - left + 1, bottom - top + 1);
    let margin = glyph_width.max(glyph_height) / 16;
    let size = glyph_width.max(glyph_height) + 2 * margin;
    let (offset_x, offset_y) = ((size - glyph_width) / 2, (size - glyph_height) / 2);
    // Transparent pixels keep the glyph's colour, so scaling the icon down does not blend a
    // dark fringe into a white glyph.
    let mut pixels = [value, value, value, 0].repeat(size * size);
    for y in 0..glyph_height {
        for x in 0..glyph_width {
            let target = ((offset_y + y) * size + offset_x + x) * 4;
            pixels[target..target + 4].copy_from_slice(&[
                value,
                value,
                value,
                alpha[(top + y) * width + left + x],
            ]);
        }
    }
    (pixels, size as u32)
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let monochrome = app.state::<SettingsStore>().snapshot().monochrome_tray_icon;

    let icon = tray_icon(app, monochrome)?;
    let builder = TrayIconBuilder::with_id(TRAY_ID);
    let builder = if monochrome {
        builder.icon_templated(icon)
    } else {
        builder.icon(icon)
    };
    builder
        .menu(&menu(app)?)
        .tooltip("GmailDock")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = window::show_main_window(tray.app_handle());
            }
        })
        .on_menu_event(|app, event| handle_menu_event(app, event.id().as_ref()))
        .build(app)?;

    Ok(())
}

/// Rebuilds the tray menu so it reflects the current settings and update state.
pub fn refresh(app: &AppHandle) {
    // Queue from a worker: run_on_main_thread may execute inline on the GUI thread.
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let handle = app.clone();
        if let Err(error) = app.run_on_main_thread(move || refresh_now(&handle)) {
            log::warn!("could not schedule tray refresh: {error}");
        }
    });
}

fn refresh_now(app: &AppHandle) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    // The icon follows the setting and, when monochrome, the taskbar theme.
    let monochrome = app.state::<SettingsStore>().snapshot().monochrome_tray_icon;
    match tray_icon(app, monochrome) {
        Ok(icon) => {
            let result = if monochrome {
                tray.set_icon_templated(Some(icon))
            } else {
                tray.set_icon(Some(icon))
            };
            if let Err(error) = result {
                log::warn!("could not update the tray icon: {error}");
            }
        }
        Err(error) => log::warn!("could not build the tray icon: {error}"),
    }
    match menu(app) {
        Ok(menu) => {
            if let Err(error) = tray.set_menu(Some(menu)) {
                log::warn!("could not update the tray menu: {error}");
            }
        }
        Err(error) => log::warn!("could not build the tray menu: {error}"),
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let current = app.state::<SettingsStore>().snapshot();
    let updates = updater::status(app);

    let mut preferences = SubmenuBuilder::new(app, "Preferences");
    for preference in &PREFERENCES {
        let mut probe = current.clone();
        let checked = *(preference.field)(&mut probe);
        preferences = preferences.item(
            &CheckMenuItemBuilder::with_id(
                format!("{PREFERENCE_PREFIX}{}", preference.key),
                preference.label,
            )
            .checked(checked)
            .build(app)?,
        );
    }

    let mut zoom = SubmenuBuilder::new(app, "Zoom");
    for (index, level) in ZOOM_LEVELS.iter().enumerate() {
        zoom = zoom.item(
            &CheckMenuItemBuilder::with_id(
                format!("{ZOOM_PREFIX}{index}"),
                format!("{}%", (level * 100.0).round()),
            )
            .checked(same_zoom(*level, current.zoom))
            .build(app)?,
        );
    }

    let shortcut_error = crate::preferences::shortcut_error();
    let active_shortcut = current
        .shortcut
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut shortcut = SubmenuBuilder::new(app, "Show or hide shortcut");
    for (index, accelerator) in SHORTCUTS.iter().enumerate() {
        shortcut = shortcut.item(
            &CheckMenuItemBuilder::with_id(
                format!("{SHORTCUT_PREFIX}{index}"),
                shortcut_label(accelerator),
            )
            .checked(shortcut_error.is_none() && active_shortcut == Some(*accelerator))
            .build(app)?,
        );
    }
    if let Some(custom) = active_shortcut.filter(|value| !SHORTCUTS.contains(value)) {
        // A shortcut set in an older version stays selected until another one is picked.
        shortcut = shortcut.item(
            &CheckMenuItemBuilder::with_id("shortcut:custom", shortcut_label(custom))
                .checked(shortcut_error.is_none())
                .build(app)?,
        );
    }
    shortcut = shortcut.separator().item(
        &CheckMenuItemBuilder::with_id("shortcut:off", "Off")
            .checked(active_shortcut.is_none())
            .build(app)?,
    );

    if shortcut_error.is_some() {
        shortcut = shortcut.item(
            &MenuItemBuilder::with_id(
                "shortcut_unavailable",
                "Shortcut unavailable — open Preferences",
            )
            .enabled(false)
            .build(app)?,
        );
    }
    let troubleshooting = SubmenuBuilder::new(app, "Troubleshooting")
        .text("open_logs", "Open logs folder")
        .text("diagnostics", "Diagnostics and reset preferences…")
        .text("downloads", "Open Downloads folder")
        .build()?;

    let version = MenuItemBuilder::with_id(
        "version",
        format!("GmailDock {}", app.package_info().version),
    )
    .enabled(false)
    .build(app)?;

    let mut builder = MenuBuilder::new(app)
        .item(&version)
        .separator()
        .text("accounts", "Accounts...")
        .text("browser", "Open in browser")
        .text("reload", "Reload")
        .separator()
        .text("preferences", "Preferences…")
        .item(&preferences.build()?)
        .item(&zoom.build()?)
        .item(&shortcut.build()?)
        .separator();

    if updates.installing {
        builder = builder.item(
            &MenuItemBuilder::with_id("installing", "Installing update...")
                .enabled(false)
                .build(app)?,
        );
    } else if let Some(version) = updates
        .available
        .filter(|version| current.skipped_version.as_deref() != Some(version.as_str()))
    {
        builder = builder
            .text("install_update", format!("Install update ({version})"))
            .text("whats_new", format!("What's new in {version}"))
            .text("skip_update", format!("Skip {version}"));
    }
    builder = builder.text("check_updates", "Check for updates");

    builder
        .separator()
        .text("about", "About GmailDock")
        .item(&troubleshooting)
        .separator()
        .text("quit", "Quit")
        .build()
}

/// Shows a notification, or logs why it could not be shown.
pub fn notify(app: &AppHandle, title: &str, body: &str) {
    if let Err(error) = app.notification().builder().title(title).body(body).show() {
        log::warn!("could not show a notification: {error}");
    }
}

fn change_setting(app: &AppHandle, change: impl FnOnce(&mut AppSettings)) {
    let mut next = app.state::<SettingsStore>().snapshot();
    change(&mut next);
    if let Err(error) = settings::apply(app, next) {
        log::warn!("could not save the setting from the tray: {error}");
        notify(app, "GmailDock could not change that setting", &error);
        // Put the checkmarks back to what is actually saved.
        refresh(app);
    }
}

fn handle_menu_event(app: &AppHandle, id: &str) {
    if let Some(key) = id.strip_prefix(PREFERENCE_PREFIX) {
        if let Some(preference) = PREFERENCES.iter().find(|p| p.key == key) {
            change_setting(app, |settings| {
                let value = (preference.field)(settings);
                *value = !*value;
            });
        }
        return;
    }
    if let Some(index) = id.strip_prefix(ZOOM_PREFIX) {
        if let Some(level) = index.parse::<usize>().ok().and_then(|i| ZOOM_LEVELS.get(i)) {
            change_setting(app, |settings| settings.zoom = *level);
        }
        return;
    }
    if let Some(choice) = id.strip_prefix(SHORTCUT_PREFIX) {
        match choice {
            "off" => change_setting(app, |settings| settings.shortcut = None),
            // Re-selecting the current custom shortcut changes nothing; just keep it checked.
            "custom" => refresh(app),
            index => {
                if let Some(accelerator) =
                    index.parse::<usize>().ok().and_then(|i| SHORTCUTS.get(i))
                {
                    change_setting(app, |settings| {
                        settings.shortcut = Some((*accelerator).to_owned());
                    });
                }
            }
        }
        return;
    }

    match id {
        "preferences" | "diagnostics" => crate::preferences::open(app),
        "downloads" => crate::downloads::open_folder(app),
        "accounts" => {
            if let Some(window) = window::show_main_window(app) {
                if let Ok(url) = tauri::Url::parse(window::ACCOUNTS_URL) {
                    if let Err(error) = window.navigate(url) {
                        log::warn!("could not open the Google account chooser: {error}");
                    }
                }
            }
        }
        "browser" => open_url(window::GMAIL_URL),
        "reload" => {
            if let Some(window) = window::show_main_window(app) {
                if let Err(error) = window.reload() {
                    log::warn!("could not reload Gmail: {error}");
                }
            }
        }
        "check_updates" => updater::check_from_tray(app.clone()),
        "install_update" => updater::install_from_tray(app.clone()),
        "whats_new" => {
            if let Some(version) = updater::status(app).available {
                open_url(&format!("{REPOSITORY_URL}/releases/tag/v{version}"));
            }
        }
        "skip_update" => {
            if let Some(version) = updater::status(app).available {
                change_setting(app, |settings| settings.skipped_version = Some(version));
            }
        }
        "about" => open_url(REPOSITORY_URL),
        "open_logs" => open_logs(app),
        "quit" => app.exit(0),
        _ => {}
    }
}

fn open_url(url: &str) {
    if let Err(error) = tauri_plugin_opener::open_url(url, None::<&str>) {
        log::warn!("could not open {url} in the browser: {error}");
    }
}

fn open_logs(app: &AppHandle) {
    let result = app
        .path()
        .app_log_dir()
        .map_err(|error| error.to_string())
        .and_then(|dir| {
            fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
            tauri_plugin_opener::open_path(&dir, None::<&str>).map_err(|error| error.to_string())
        });

    if let Err(error) = result {
        log::warn!("could not open the logs folder: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::{monochrome_pixels, shortcut_label, PREFERENCES, SHORTCUTS, ZOOM_LEVELS};
    use crate::settings::{clamp_zoom, AppSettings, DEFAULT_SHORTCUT};

    /// The 128 px app icon as RGBA.
    fn app_icon() -> (Vec<u8>, u32, u32) {
        let decoder = png::Decoder::new(std::io::Cursor::new(
            &include_bytes!("../icons/128x128.png")[..],
        ));
        let mut reader = decoder.read_info().expect("icon header");
        let mut pixels = vec![0; reader.output_buffer_size().expect("icon size")];
        let info = reader.next_frame(&mut pixels).expect("icon pixels");
        assert_eq!(
            info.color_type,
            png::ColorType::Rgba,
            "test expects an RGBA icon"
        );
        pixels.truncate(info.buffer_size());
        (pixels, info.width, info.height)
    }

    #[test]
    fn monochrome_keeps_only_the_coloured_glyph() {
        // A 20x20 white tile with a grey outline and a red 8x6 block at (6, 7).
        let size = 20;
        let mut tile = Vec::new();
        for y in 0..size {
            for x in 0..size {
                let edge = x == 0 || y == 0 || x == size - 1 || y == size - 1;
                let glyph = (6..14).contains(&x) && (7..13).contains(&y);
                tile.extend_from_slice(match (glyph, edge) {
                    (true, _) => &[252, 65, 61, 255],
                    (false, true) => &[220, 229, 232, 255],
                    (false, false) => &[255, 255, 255, 255],
                });
            }
        }

        let (pixels, side) = monochrome_pixels(&tile, size, size, true);
        // Cropped to the 8 px wide glyph, square, without a margin at this size.
        assert_eq!(side, 8);
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] == 255)
            .count();
        assert_eq!(opaque, 8 * 6, "only the red block is kept");
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 0 || p[3] == 255));
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == [255, 255, 255]));

        let (dark, _) = monochrome_pixels(&tile, size, size, false);
        assert!(dark.as_chunks::<4>().0.iter().all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    fn monochrome_app_icon_is_a_clean_glyph() {
        let (rgba, width, height) = app_icon();
        let (pixels, side) = monochrome_pixels(&rgba, width, height, true);
        assert_eq!(pixels.len(), (side * side * 4) as usize);
        assert!(pixels
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[..3] == [255, 255, 255]));

        // The white tile is gone: the corners are transparent and the glyph is a minority of
        // the pixels, yet it fills the icon edge to edge (cropped, apart from a thin margin).
        let alpha = |x: u32, y: u32| pixels[((y * side + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(side - 1, side - 1), 0);
        let opaque = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[3] > 200)
            .count();
        let area = (side * side) as usize;
        assert!(
            opaque * 100 > area * 20 && opaque * 100 < area * 75,
            "{opaque} of {area}"
        );
        let (mut min_x, mut max_x) = (side, 0);
        for y in 0..side {
            for x in 0..side {
                if alpha(x, y) > 0 {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                }
            }
        }
        assert!(
            (max_x - min_x + 1) * 100 >= side * 85,
            "glyph is not cropped"
        );
        assert!(
            side < width,
            "the tile around the glyph was not cropped away"
        );
    }

    #[test]
    fn each_preference_toggles_its_own_field() {
        for preference in &PREFERENCES {
            let mut settings = AppSettings::default();
            let before = serde_json::to_value(&settings).expect("serializable");
            let value = (preference.field)(&mut settings);
            *value = !*value;
            let after = serde_json::to_value(&settings).expect("serializable");

            let changed: Vec<_> = after
                .as_object()
                .expect("object")
                .iter()
                .filter(|(key, value)| before[key.as_str()] != **value)
                .map(|(key, _)| key.as_str())
                .collect();
            assert_eq!(changed, [preference.key]);
        }
    }

    #[test]
    fn zoom_levels_are_within_the_saved_range() {
        for level in ZOOM_LEVELS {
            assert_eq!(clamp_zoom(level), level);
        }
        assert!(ZOOM_LEVELS.contains(&AppSettings::default().zoom));
    }

    #[test]
    fn default_shortcut_is_offered() {
        assert_eq!(SHORTCUTS[0], DEFAULT_SHORTCUT);
    }

    #[test]
    fn shortcut_labels_read_like_the_keyboard() {
        let expected = if cfg!(target_os = "macos") {
            ["Cmd+Shift+G", "Cmd+Option+G"]
        } else {
            ["Ctrl+Shift+G", "Ctrl+Alt+G"]
        };
        assert_eq!(shortcut_label(SHORTCUTS[0]), expected[0]);
        assert_eq!(shortcut_label(SHORTCUTS[1]), expected[1]);
    }
}
