# Security policy

## Reporting a vulnerability

Please do not open a public issue for a security problem.

Use GitHub's private vulnerability reporting:
https://github.com/nooblk-98/gmaildock/security/advisories/new

Include the GmailDock version (shown at the top of the tray menu), your platform, and the steps
needed to reproduce the issue.

## What GmailDock does with your data

GmailDock renders `mail.google.com` in your operating system's webview. It has
no servers, does not upload or store your mail, and does not store credentials.
The injected script reads the Inbox unread count from the sidebar and the sender
and subject of unread messages in the open Inbox list, and hides the Google
Account and Google apps entries. The sender and subject are only used for the
new mail notification and are never logged. Settings and logs stay on your
machine.

The updater contacts GitHub to check for new releases.

## Areas that matter for reports

- The script injected into Gmail (`src-tauri/src/injected.js`).
- Navigation and popup handling (`src-tauri/src/window.rs`).
- The updater and its signature verification.
- Local settings and log files.

## Supported versions

Only the latest release receives security fixes.
