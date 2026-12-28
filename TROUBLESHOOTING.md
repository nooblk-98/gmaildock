# Troubleshooting

Common problems and fixes for GmailDock. If yours is not listed, [open an issue](https://github.com/nooblk-98/gmaildock/issues) with your OS version, package type, the GmailDock version (the top line of the tray menu), and the log file from tray → **Troubleshooting** → **Open logs folder**.

## Installing: security warnings

Builds currently have no paid OS code signing or Apple notarization. Download only from this repository's [Releases page](https://github.com/nooblk-98/gmaildock/releases).

- **macOS:** if Gatekeeper blocks a trusted download, use System Settings → Privacy & Security → **Open Anyway**.
- **Windows:** an unsigned build may trigger SmartScreen.

## Linux

- **No tray icon:** GNOME may need an AppIndicator extension to display the tray.
- **Unread badge:** dock badges require a desktop that supports the Unity launcher API. The window title and tray tooltip also show unread counts.
- **Global shortcut:** shortcuts can fail on Wayland or when another application reserves the keys. The tray then shows **Shortcut unavailable**; pick another shortcut there.

## Resetting preferences

Quit GmailDock and delete `settings.json` from its settings folder. The next start uses the defaults and keeps your Google session.

- **Windows:** `%APPDATA%\app.rustgmail.desktop`
- **macOS:** `~/Library/Application Support/app.rustgmail.desktop`
- **Linux:** `~/.config/app.rustgmail.desktop`

## Notifications

After denying notifications, enable GmailDock in your OS notification settings. The desktop notification plugin cannot reliably report OS denial.

New mail notifications show the sender and subject while Gmail's Inbox list is open, including when GmailDock is hidden or minimized. If another view or a message is open, they show only the unread count.

## Downloads

Downloads finish with a notification even when WebKit omits the destination. **Troubleshooting → Open Downloads folder** reveals the latest downloaded file when available.

## Uninstalling

Before uninstalling, turn off **Start at login** (tray → Preferences). Removing a macOS app by dragging it to Trash does not run an uninstall hook. If you already removed it:

- **macOS:** delete its GmailDock LaunchAgent in `~/Library/LaunchAgents`.
- **Linux:** remove its GmailDock entry in `~/.config/autostart`.
- **Windows:** disable its entry in Startup Apps.
