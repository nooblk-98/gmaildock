use std::{
    sync::{
        atomic::{AtomicBool, AtomicU32, Ordering},
        Arc,
    },
    time::Duration,
};

use tauri::{
    webview::{NewWindowFeatures, NewWindowResponse, PageLoadEvent},
    AppHandle, Manager, WebviewWindow, Wry,
};

use crate::{
    badge::WINDOW_TITLE,
    downloads,
    settings::{AppSettings, SettingsStore},
};

pub const LABEL: &str = "main";
pub const GMAIL_URL: &str = "https://mail.google.com/";
pub const ACCOUNTS_URL: &str =
    "https://accounts.google.com/AccountChooser?service=mail&continue=https://mail.google.com/mail/";
pub const MINIMIZED_ARG: &str = "--minimized";
/// Label prefix for pop-up windows GmailDock creates itself; their size is not remembered.
pub const POPUP_PREFIX: &str = "popup-";

static POPUP_COUNT: AtomicU32 = AtomicU32::new(0);

/// How long to wait for the first page load before showing the window anyway.
const REVEAL_FALLBACK: Duration = Duration::from_secs(4);

pub fn show_main_window(app: &AppHandle) -> Option<WebviewWindow> {
    let window = app.get_webview_window(LABEL)?;
    reveal(&window);
    Some(window)
}

pub fn toggle_window(app: &AppHandle) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    if window.is_visible().unwrap_or(false) && window.is_focused().unwrap_or(false) {
        hide(&window);
    } else {
        reveal(&window);
    }
}

/// Hides the window to the tray and lets WebView2 give back memory while it is hidden.
pub fn hide(window: &WebviewWindow) {
    if let Err(error) = window.hide() {
        log::warn!("could not hide the window: {error}");
    }
    set_low_memory(window, true);
}

/// Minimizing to the taskbar saves memory the same way hiding to the tray does; restoring the
/// window brings it back. Called on resize, which is how Windows reports both.
pub fn follow_minimized(window: &WebviewWindow) {
    if window.is_minimized().unwrap_or(false) {
        set_low_memory(window, true);
    } else if window.is_visible().unwrap_or(false) {
        set_low_memory(window, false);
    }
}

/// Whether the main webview was last asked to keep less memory.
static LOW_MEMORY: AtomicBool = AtomicBool::new(false);

/// Asks WebView2 to keep less memory while the window is hidden. Unlike suspending the page,
/// Gmail keeps running, so new mail notifications and the unread badge still work.
/// Runtimes older than the API (WebView2 114) just log a warning and keep the default.
fn set_low_memory(window: &WebviewWindow, low: bool) {
    // Resizing reports the same state many times; only tell WebView2 about changes.
    if LOW_MEMORY.swap(low, Ordering::Relaxed) == low {
        return;
    }
    #[cfg(windows)]
    {
        let result = window.with_webview(move |webview| {
            if let Err(error) = apply_memory_target(&webview, low) {
                log::warn!("could not change the WebView2 memory target: {error}");
            }
        });
        if let Err(error) = result {
            log::warn!("could not reach the webview to change its memory target: {error}");
        }
    }
    #[cfg(not(windows))]
    let _ = (window, low);
}

#[cfg(windows)]
fn apply_memory_target(
    webview: &tauri::webview::PlatformWebview,
    low: bool,
) -> windows_core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core::Interface;

    let level = if low {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    // SAFETY: the controller comes from Tauri and is only used on the webview's own thread,
    // inside with_webview.
    unsafe {
        webview
            .controller()
            .CoreWebView2()?
            .cast::<ICoreWebView2_19>()?
            .SetMemoryUsageTargetLevel(level)
    }
}

pub fn create(app: &AppHandle, settings: AppSettings) -> tauri::Result<WebviewWindow> {
    let start_hidden = settings.start_minimized && std::env::args().any(|arg| arg == MINIMIZED_ARG);
    let show_on_load = !start_hidden;

    let revealed = Arc::new(AtomicBool::new(false));
    let page_revealed = Arc::clone(&revealed);
    let loaded_once = Arc::new(AtomicBool::new(false));
    let navigation_app = app.clone();

    let gmail_url = tauri::Url::parse(GMAIL_URL).map_err(std::io::Error::other)?;
    let window =
        tauri::WebviewWindowBuilder::new(app, LABEL, tauri::WebviewUrl::External(gmail_url))
            .title(WINDOW_TITLE)
            .visible(false)
            .inner_size(1200.0, 780.0)
            .min_inner_size(780.0, 540.0)
            // Let Gmail receive HTML5 drag events. Tauri's native handler replaces WebView2's
            // handler on Windows, which prevents recipient chips moving between To/Cc/Bcc.
            .disable_drag_drop_handler()
            .initialization_script_for_all_frames(include_str!("injected.js"))
            .on_page_load(move |window, payload| {
                if payload.event() != PageLoadEvent::Finished {
                    return;
                }
                if !loaded_once.swap(true, Ordering::Relaxed)
                    && show_on_load
                    && !page_revealed.swap(true, Ordering::Relaxed)
                {
                    reveal(&window);
                }
            })
            .on_navigation(move |url| navigation_allowed(&navigation_app, url))
            .on_new_window(new_window_handler(app.clone()))
            .on_download(downloads::handle)
            .build()?;

    if let Err(error) = window.set_zoom(settings.zoom) {
        log::warn!("could not restore zoom: {error}");
    }
    if start_hidden {
        set_low_memory(&window, true);
    }

    if show_on_load {
        let app = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(REVEAL_FALLBACK);
            if revealed.swap(true, Ordering::Relaxed) {
                return;
            }
            if let Some(window) = app.get_webview_window(LABEL) {
                if !window.is_visible().unwrap_or(false) {
                    log::info!("showing the window before Gmail finished loading");
                    reveal(&window);
                }
            }
        });
    }

    Ok(window)
}

fn navigation_allowed(app: &AppHandle, url: &tauri::Url) -> bool {
    let settings = app.state::<SettingsStore>().snapshot();
    if allow_in_app(url, settings.open_external_in_browser) {
        return true;
    }
    open_externally(url);
    false
}

fn new_window_handler(
    app: AppHandle,
) -> impl Fn(tauri::Url, NewWindowFeatures) -> NewWindowResponse<Wry> + Send + 'static {
    move |url, features| {
        if belongs_in_main_window(&url) {
            navigate_main_window(&app, url);
            return NewWindowResponse::Deny;
        }
        let settings = app.state::<SettingsStore>().snapshot();
        if !allow_in_app_popup(&url, settings.open_external_in_browser) {
            open_externally(&url);
            return NewWindowResponse::Deny;
        }
        if url.scheme() != "about" {
            return NewWindowResponse::Allow;
        }
        // A blank pop-up gets its real address later, after this check has run. Build the
        // window ourselves so that later navigation goes through the same link rule.
        match open_blank_popup(&app, features) {
            Ok(window) => NewWindowResponse::Create { window },
            Err(error) => {
                log::warn!("could not open the pop-up window: {error}");
                NewWindowResponse::Allow
            }
        }
    }
}

/// Pop-ups that replace what the main window shows instead of adding a window of their own:
/// signing in and switching between signed-in accounts.
fn belongs_in_main_window(url: &tauri::Url) -> bool {
    is_gmail_sign_in_url(url) || is_gmail_account_switch_url(url)
}

/// The account menu opens another signed-in account's mailbox (mail.google.com/mail/u/1/)
/// in a new tab. Compose, print and message pop-outs carry a `view` parameter and keep
/// their own window.
fn is_gmail_account_switch_url(url: &tauri::Url) -> bool {
    if url.scheme() != "https" || url.host_str() != Some("mail.google.com") {
        return false;
    }
    let mailbox_path = match url.path().strip_prefix("/mail") {
        Some("" | "/") => true,
        Some(rest) => rest
            .strip_prefix("/u/")
            .map(|account| account.strip_suffix('/').unwrap_or(account))
            .is_some_and(|account| {
                !account.is_empty() && account.bytes().all(|b| b.is_ascii_digit())
            }),
        None => false,
    };
    mailbox_path && !url.query_pairs().any(|(key, _)| key == "view")
}

/// Sign-in pop-ups that are explicitly returning to Gmail belong in the main window.
fn is_gmail_sign_in_url(url: &tauri::Url) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || !is_accounts_host(url.host_str().unwrap_or_default())
    {
        return false;
    }
    let path = url.path();
    let oauth_path = path == "/signin/oauth"
        || path.starts_with("/signin/oauth/")
        || path == "/v3/signin/oauth"
        || path.starts_with("/v3/signin/oauth/");
    if oauth_path {
        return false;
    }
    let sign_in_path = path.starts_with("/AccountChooser")
        || path == "/ServiceLogin"
        || path.starts_with("/ServiceLogin/")
        || path == "/AddSession"
        || path.starts_with("/AddSession/")
        || path.starts_with("/signin/")
        || path.starts_with("/v3/signin/")
        || path.starts_with("/signup/");
    if !sign_in_path {
        return false;
    }
    let continues_to_gmail =
        url.query_pairs()
            .find(|(key, _)| key == "continue")
            .map(|(_, value)| {
                tauri::Url::parse(&value).is_ok_and(|target| {
                    target.scheme() == "https" && target.host_str() == Some("mail.google.com")
                })
            });
    continues_to_gmail.unwrap_or(true)
        && (!path.starts_with("/signup/") || continues_to_gmail == Some(true))
}

fn navigate_main_window(app: &AppHandle, url: tauri::Url) {
    let app = app.clone();
    std::thread::spawn(move || {
        if let Some(window) = app.get_webview_window(LABEL) {
            if let Err(error) = window.navigate(url) {
                log::warn!("could not route Gmail sign-in to main window: {error}");
            }
        }
    });
}

fn open_blank_popup(app: &AppHandle, features: NewWindowFeatures) -> tauri::Result<WebviewWindow> {
    let label = format!(
        "{POPUP_PREFIX}{}",
        POPUP_COUNT.fetch_add(1, Ordering::Relaxed)
    );
    let blank = tauri::Url::parse("about:blank").map_err(std::io::Error::other)?;
    let navigation_app = app.clone();
    let navigation_label = label.clone();
    let first_navigation = Arc::new(AtomicBool::new(true));
    let first_non_about_navigation = Arc::clone(&first_navigation);
    tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::External(blank))
        .window_features(features)
        .title(WINDOW_TITLE)
        .on_document_title_changed(|window, title| {
            let _ = window.set_title(&title);
        })
        .on_navigation(move |url| {
            let is_first_non_about = url.scheme() == "about"
                || first_non_about_navigation.swap(false, Ordering::Relaxed);
            if is_first_non_about && belongs_in_main_window(url) {
                navigate_main_window(&navigation_app, url.clone());
                close_if_blank(&navigation_app, &navigation_label);
                return false;
            }
            if navigation_allowed(&navigation_app, url) {
                return true;
            }
            close_if_blank(&navigation_app, &navigation_label);
            false
        })
        .on_new_window(new_window_handler(app.clone()))
        .on_download(downloads::handle)
        .build()
}

/// A pop-up whose first page went to the browser would stay empty, so close it.
fn close_if_blank(app: &AppHandle, label: &str) {
    let app = app.clone();
    let label = label.to_owned();
    // The window cannot be queried from inside its own navigation callback.
    std::thread::spawn(move || {
        let Some(window) = app.get_webview_window(&label) else {
            return;
        };
        if window.url().is_ok_and(|url| url.scheme() == "about") {
            let _ = window.close();
        }
    });
}

fn reveal(window: &WebviewWindow) {
    set_low_memory(window, false);
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
    crate::badge::refresh(window);
}

pub fn allow_in_app(url: &tauri::Url, open_external_in_browser: bool) -> bool {
    if url.scheme() == "about" {
        return url.path() == "blank";
    }
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    // This callback also sees iframe loads on WebKitGTK and WKWebView, and it cannot
    // tell them apart from clicks. Keep every Google host in the app and only send
    // Docs editor pages out, so Gmail's Calendar, Keep, Tasks, Meet and reCAPTCHA
    // frames keep loading.
    !open_external_in_browser
        || (is_google_host(url.host_str().unwrap_or_default()) && !is_docs_editor(url))
}

/// New windows (window.open, target=_blank) are where Gmail's email and apps-menu links
/// land; frame loads never come through here. In-app: Gmail, sign-in and account
/// switching, attachments. Everything else, including Docs, Drive and Meet, goes to
/// the browser.
pub fn allow_in_app_popup(url: &tauri::Url, open_external_in_browser: bool) -> bool {
    if url.scheme() == "about" {
        return url.path() == "blank";
    }
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let host = url.host_str().unwrap_or_default();
    if !open_external_in_browser {
        return is_google_host(host);
    }
    host == "mail.google.com"
        || host == "accounts.youtube.com"
        || is_accounts_host(host)
        || is_legacy_account_url(url, host)
        || is_attachment_host(host)
        || is_apps_script_host(host)
}

/// Docs editor pages: docs.google.com/{document,spreadsheets,presentation,forms}/...
/// ending in /edit, with the optional /u/<n>/ or /a/<domain>/ prefixes. Preview,
/// picker and viewer paths are not editor pages.
fn is_docs_editor(url: &tauri::Url) -> bool {
    if url.host_str() != Some("docs.google.com") {
        return false;
    }
    let Some(segments) = url.path_segments().map(|segments| {
        segments
            .filter(|segment| !segment.is_empty())
            .collect::<Vec<_>>()
    }) else {
        return false;
    };
    if segments.last() != Some(&"edit") {
        return false;
    }
    let Some(kind) = segments.iter().position(|segment| {
        matches!(
            *segment,
            "document" | "spreadsheets" | "presentation" | "forms"
        )
    }) else {
        return false;
    };
    // The file is identified by /d/<id>/ (or /d/e/<id>/ for Forms) between the kind and
    // the final /edit. Only the presence of a non-empty segment after /d/ is checked.
    segments[kind + 1..segments.len() - 1]
        .windows(2)
        .any(|pair| pair[0] == "d" && !pair[1].is_empty())
}

/// accounts.google.com and the country domains used by the SetSID redirect
/// (accounts.google.lk, accounts.google.co.uk, ...).
fn is_accounts_host(host: &str) -> bool {
    host.strip_prefix("accounts.").is_some_and(is_google_domain)
}

/// Google's older sign-out and sign-in plumbing redirects through
/// www.google.com/accounts/... and its country domains (www.google.co.uk/accounts/...).
fn is_legacy_account_url(url: &tauri::Url, host: &str) -> bool {
    let path = url.path();
    host.strip_prefix("www.").is_some_and(is_google_domain)
        && (path == "/accounts" || path.starts_with("/accounts/"))
}

/// Gmail add-ons run on Apps Script and ask for permission in a pop-up that reports back
/// to Gmail, so it has to stay in the app: script.google.com and the per-script sandbox
/// hosts such as n-abc123-0lu-script.googleusercontent.com.
fn is_apps_script_host(host: &str) -> bool {
    host == "script.google.com"
        || host
            .strip_suffix("-script.googleusercontent.com")
            .is_some_and(|prefix| {
                !prefix.is_empty()
                    && prefix
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
}

fn is_attachment_host(host: &str) -> bool {
    matches!(
        host,
        "mail.googleusercontent.com"
            | "mail-attachment.googleusercontent.com"
            | "docs.googleusercontent.com"
            | "lh3.googleusercontent.com"
            | "lh4.googleusercontent.com"
            | "lh5.googleusercontent.com"
            | "lh6.googleusercontent.com"
    ) || is_drive_download_host(host)
}

fn is_google_host(host: &str) -> bool {
    host == "accounts.youtube.com" || is_attachment_host(host) || is_google_domain(host)
}

/// Drive and Docs downloads come from per-file hosts such as doc-0s-8c-docs.googleusercontent.com.
fn is_drive_download_host(host: &str) -> bool {
    host.strip_suffix("-docs.googleusercontent.com")
        .is_some_and(|prefix| {
            !prefix.is_empty()
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// Matches google.com and Google's country domains (google.lk, google.co.uk, google.com.au, ...)
/// plus their subdomains. Sign-in redirects through accounts.google.<country>/accounts/SetSID.
fn is_google_domain(host: &str) -> bool {
    include_str!("google-domains.txt")
        .lines()
        .filter(|domain| !domain.starts_with('#') && !domain.is_empty())
        .any(|domain| {
            host == domain
                || host
                    .strip_suffix(domain)
                    .is_some_and(|prefix| prefix.ends_with('.'))
        })
}

fn open_externally(url: &tauri::Url) {
    if !matches!(url.scheme(), "http" | "https") {
        return;
    }
    log::info!("opening in the browser: {url}");
    if let Err(error) = tauri_plugin_opener::open_url(url.as_str(), None::<&str>) {
        log::warn!("could not open {url} in the browser: {error}");
    }
}

#[cfg(test)]
mod tests {
    use tauri::Url;

    use super::{
        allow_in_app, allow_in_app_popup, is_gmail_account_switch_url, is_gmail_sign_in_url,
    };

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("valid URL")
    }

    #[test]
    fn docs_editor_pages_open_in_the_browser() {
        for raw in [
            "https://docs.google.com/document/d/abc123/edit",
            "https://docs.google.com/document/d/abc123/edit/",
            "https://docs.google.com/document/d/abc123/edit?usp=sharing",
            "https://docs.google.com/document/d/abc123/edit#heading=h.1",
            "https://docs.google.com/document/u/0/d/abc123/edit",
            "https://docs.google.com/document/u/1/d/abc123/edit",
            "https://docs.google.com/document/a/example.com/d/abc123/edit",
            "https://docs.google.com/u/0/document/d/abc123/edit",
            "https://docs.google.com/a/example.com/document/d/abc123/edit",
            "https://docs.google.com/spreadsheets/d/abc123/edit",
            "https://docs.google.com/spreadsheets/u/0/d/abc123/edit",
            "https://docs.google.com/presentation/d/abc123/edit",
            "https://docs.google.com/forms/d/abc123/edit",
            "https://docs.google.com/forms/d/e/abc123/edit",
            "https://docs.google.com/forms/a/example.com/d/abc123/edit",
        ] {
            assert!(!allow_in_app(&url(raw), true), "{raw}");
        }
    }

    #[test]
    fn docs_pages_that_are_not_editors_stay_in_the_app() {
        for raw in [
            "https://docs.google.com/picker?protocol=gadgets",
            "https://docs.google.com/viewer?url=https%3A%2F%2Fexample.com%2Fa.pdf&embedded=true",
            "https://docs.google.com/document/d/abc123/preview",
            "https://docs.google.com/document/d/abc123/",
            "https://docs.google.com/document/",
        ] {
            assert!(allow_in_app(&url(raw), true), "{raw}");
        }
    }

    #[test]
    fn google_pages_and_frames_stay_in_the_app() {
        for raw in [
            "https://mail.google.com/mail/u/0/",
            "https://mail.google.com/chat/u/0/",
            "https://accounts.google.com/AddSession",
            "https://accounts.google.com/Logout",
            "https://accounts.google.lk/accounts/SetSID",
            "https://accounts.google.com.au/accounts/SetSID",
            "https://accounts.youtube.com/accounts/CheckConnection",
            "https://myaccount.google.com/",
            "https://gds.google.com/",
            "https://ogs.google.com/u/0/widget/app?hl=en",
            "https://chat.google.com/u/0/frame",
            "https://contacts.google.com/widget/hovercard/abc123",
            "https://calendar.google.com/calendar/u/0/r",
            "https://keep.google.com/u/0/",
            "https://tasks.google.com/embed/?origin=https%3A%2F%2Fmail.google.com",
            "https://meet.google.com/abc-defg-hij",
            "https://www.google.com/",
            "https://www.google.com/url?q=https%3A%2F%2Fexample.com%2F",
            "https://www.google.com/recaptcha/api2/anchor?k=x",
            "https://www.google.co.uk/",
            "https://google.de/",
            "https://mail.googleusercontent.com/attachment",
            "https://mail-attachment.googleusercontent.com/attachment/u/0/",
            "https://doc-0s-8c-docs.googleusercontent.com/docs/securesc/x",
            "about:blank",
        ] {
            assert!(allow_in_app(&url(raw), true), "{raw}");
        }
    }

    #[test]
    fn popups_only_keep_gmail_and_sign_in() {
        for raw in [
            "https://mail.google.com/mail/u/0/?view=cm&fs=1",
            "https://accounts.google.com/AddSession",
            "https://accounts.google.lk/accounts/SetSID",
            "https://accounts.youtube.com/accounts/CheckConnection",
            "https://www.google.com/accounts/Logout?continue=https%3A%2F%2Fmail.google.com",
            "https://www.google.co.uk/accounts/Logout",
            "https://script.google.com/macros/s/abc123/exec",
            "https://n-abc123-0lu-script.googleusercontent.com/userCodeAppPanel",
            "https://mail-attachment.googleusercontent.com/attachment/u/0/",
            "https://doc-0s-8c-docs.googleusercontent.com/docs/securesc/x",
            "about:blank",
        ] {
            assert!(allow_in_app_popup(&url(raw), true), "{raw}");
        }

        for raw in [
            "https://docs.google.com/document/d/abc123/edit",
            "https://docs.google.com/picker?protocol=gadgets",
            "https://drive.google.com/file/d/abc123/view",
            "https://meet.google.com/abc-defg-hij",
            "https://calendar.google.com/calendar/u/0/r",
            "https://www.google.com/url?q=https%3A%2F%2Fexample.com%2F",
            "https://www.google.com/",
            "https://www.google.com/accountsx",
            "https://-script.googleusercontent.com/",
            "https://myaccount.google.com/",
            "https://chat.google.com/u/0/frame",
            "https://example.com/",
        ] {
            assert!(!allow_in_app_popup(&url(raw), true), "{raw}");
        }
    }

    #[test]
    fn lookalike_hosts_are_not_google() {
        for raw in [
            "https://google.evil.com/",
            "https://google.com.de/",
            "https://google.co.io/",
            "https://untrusted.googleusercontent.com/",
            "https://evil.doc-0s-docs.googleusercontent.com/",
            "https://-docs.googleusercontent.com/",
            "https://notgoogle.com/",
            "https://google.com.evil.net/",
            "https://google.example/",
            "https://accounts.google.co.uk.evil.com/",
            "https://docs.google.com.evil.com/document/d/abc/edit",
            "https://mail.google.com.evil.com/",
            "https://mail-google.com/",
            "https://chat.google.evil.com/",
            "https://n-abc-script.googleusercontent.com.evil.com/",
            "https://www.google.com.evil.com/accounts/Logout",
        ] {
            assert!(!allow_in_app(&url(raw), true), "{raw}");
            assert!(!allow_in_app_popup(&url(raw), true), "{raw}");
        }
    }

    #[test]
    fn setting_off_keeps_google_pages_in_the_app() {
        assert!(!allow_in_app(&url("https://example.com/"), true));
        assert!(allow_in_app(&url("https://example.com/"), false));
        assert!(allow_in_app(
            &url("https://docs.google.com/document/d/abc123/edit"),
            false
        ));
        assert!(allow_in_app_popup(
            &url("https://calendar.google.com/calendar/u/0/r"),
            false
        ));
        assert!(!allow_in_app_popup(&url("https://example.com/"), false));
    }

    #[test]
    fn gmail_sign_in_popup_urls_are_routed_but_oauth_and_other_returns_are_not() {
        for raw in [
            "https://accounts.google.com/AccountChooser/signinchooser?service=mail",
            "https://accounts.google.com/AccountChooser/signinchooser?service=mail&continue=https%3A%2F%2Fmail.google.com%2Fmail%2F&flowName=GlifWebSignIn&flowEntry=AccountChooser",
            "https://accounts.google.com/signup/v2/createaccount?service=mail&continue=https%3A%2F%2Fmail.google.com%2Fmail%2F",
            "https://accounts.google.com/signup/v2/webcreateaccount?continue=https%3A%2F%2Fmail.google.com%2Fmail%2F",
            "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmail.google.com%2Fmail%2F",
            "https://accounts.google.com/AddSession?continue=https%3A%2F%2Fmail.google.com",
            "https://accounts.google.com/signin/v2/identifier",
            "https://accounts.google.com/v3/signin/identifier",
        ] { assert!(is_gmail_sign_in_url(&url(raw)), "{raw}"); }
        for raw in [
            "https://accounts.google.com/o/oauth2/v2/auth?continue=https%3A%2F%2Fmail.google.com",
            "https://accounts.google.com/signin/oauth/consent?client_id=x",
            "https://accounts.google.com/v3/signin/oauth/consent?client_id=x",
            "https://accounts.google.com/signup/v2/createaccount?service=mail",
            "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fevil.example",
            "https://accounts.google.com.evil.com/ServiceLogin",
            "https://accounts.google.com/Logout",
            "https://accounts.google.com/ServiceLogin?continue=https%3A%2F%2Fmail.google.com.evil.com",
        ] { assert!(!is_gmail_sign_in_url(&url(raw)), "{raw}"); }
    }

    #[test]
    fn account_switch_popups_are_routed_but_gmail_pop_outs_are_not() {
        for raw in [
            "https://mail.google.com/mail/u/1/",
            "https://mail.google.com/mail/u/1",
            "https://mail.google.com/mail/u/12/#inbox",
            "https://mail.google.com/mail/u/0/?authuser=0",
            "https://mail.google.com/mail/?authuser=2",
            "https://mail.google.com/mail",
        ] {
            assert!(is_gmail_account_switch_url(&url(raw)), "{raw}");
        }
        for raw in [
            "https://mail.google.com/mail/u/0/?view=cm&fs=1&to=a%40example.com",
            "https://mail.google.com/mail/u/0/?ik=abc&view=pt&search=all",
            "https://mail.google.com/mail/u/0/?ui=2&view=btop",
            "https://mail.google.com/chat/u/0/",
            "https://mail.google.com/mail/u/x/",
            "https://mail.google.com/mail/u/",
            "https://mail.google.com/mailbox/u/1/",
            "https://mail.google.com/mail/u/1/attachment",
            "http://mail.google.com/mail/u/1/",
            "https://mail.google.com.evil.com/mail/u/1/",
            "https://accounts.google.com/mail/u/1/",
        ] {
            assert!(!is_gmail_account_switch_url(&url(raw)), "{raw}");
        }
    }

    #[test]
    fn non_web_navigations_are_never_allowed() {
        assert!(!allow_in_app(&url("file:///etc/passwd"), false));
        assert!(!allow_in_app(&url("data:text/html,hello"), false));
        assert!(!allow_in_app_popup(&url("file:///etc/passwd"), false));
    }
}
