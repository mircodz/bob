//! One native child of `main`. The sidebar serializes commands across owners. A null
//! rectangle hides the current owner; a new owner or explicit navigation revision
//! replaces the child so late page events keep their original identity.
//! Navigation hooks are not a network sandbox: they don't filter HTTP subresources.
//! Tauri's resource hook covers the bundled app protocol, not a Vite dev server.
//! Incognito storage on Windows requires WebView2 101 or newer.

use crate::CmdResult;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use tauri::{
    http,
    webview::{NewWindowResponse, PageLoadEvent, PermissionResponse},
    AppHandle, Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, Rect, State, Url,
    Webview, WebviewBuilder, WebviewUrl,
};
use tokio::sync::Mutex;

#[derive(Default)]
pub(crate) struct BrowserState(Mutex<Option<Preview>>);

struct Preview {
    owner: String,
    revision: u64,
    child: Webview,
}

#[derive(Deserialize)]
pub(crate) struct Bounds {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Bounds {
    fn rect(self) -> CmdResult<Rect> {
        if !(0.0..=65536.0).contains(&self.x)
            || !(0.0..=65536.0).contains(&self.y)
            || !(1.0..=65536.0).contains(&self.width)
            || !(1.0..=65536.0).contains(&self.height)
        {
            return Err("Invalid browser bounds".into());
        }
        Ok(Rect {
            position: LogicalPosition::new(self.x, self.y).into(),
            size: LogicalSize::new(self.width, self.height).into(),
        })
    }
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default().trim_end_matches('.')
}

fn local_alias(name: &str) -> bool {
    name == "localhost"
        || name
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(|ip| {
                let ip = ip.to_canonical();
                ip.is_loopback() || ip.is_unspecified()
            })
}

fn allowed(url: &Url, dev: Option<&Url>, local_only: bool) -> bool {
    let name = host(url);
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || name.is_empty()
        || name.ends_with(".localhost")
        || url.port() == Some(0)
        || (local_only && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        return false;
    }
    // The dev server is reachable under multiple names, including IP literals.
    !dev.is_some_and(|dev| {
        url.port_or_known_default() == dev.port_or_known_default()
            && (name == host(dev) || local_alias(name))
    })
}

#[derive(Clone, Serialize)]
struct Navigation<'a> {
    owner: &'a str,
    revision: u64,
    url: &'a str,
    status: &'static str,
}

fn report(app: &AppHandle, owner: &str, revision: u64, url: &str, status: &'static str) {
    let _ = app.emit_to(
        EventTarget::webview("main"),
        "bob:browser-navigation",
        Navigation {
            owner,
            revision,
            url,
            status,
        },
    );
}

fn create_child(
    main: &Webview,
    owner: &str,
    revision: u64,
    url: &str,
    local_only: bool,
    rect: Rect,
) -> CmdResult<Webview> {
    let app = main.app_handle().clone();
    let url = Url::parse(url).map_err(|_| "Enter a valid HTTP or HTTPS URL")?;
    let dev = app.config().build.dev_url.clone();
    if !allowed(&url, dev.as_ref(), local_only) {
        return Err("This URL is not allowed in the sidebar browser".into());
    }

    let owner = owner.to_owned();
    let nav_owner = owner.clone();
    let label = format!("browser-{}", uuid::Uuid::new_v4());
    let builder = WebviewBuilder::new(label, WebviewUrl::External(url))
        .focused(false)
        .incognito(true)
        .devtools(false)
        .general_autofill_enabled(false)
        .disable_drag_drop_handler()
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(|_, _| false)
        .on_web_resource_request(|_, response| {
            *response = http::Response::default();
            *response.status_mut() = http::StatusCode::FORBIDDEN;
        })
        .on_navigation(move |url| {
            let allow = allowed(url, dev.as_ref(), local_only);
            if !allow {
                report(&app, &nav_owner, revision, "", "blocked");
            }
            allow
        })
        .on_page_load(move |view, page| {
            let app = view.app_handle();
            if !allowed(page.url(), app.config().build.dev_url.as_ref(), local_only) {
                report(app, &owner, revision, "", "blocked");
                return;
            }
            let status = match page.event() {
                PageLoadEvent::Started => "loading",
                PageLoadEvent::Finished => "finished",
            };
            report(app, &owner, revision, page.url().as_str(), status);
        });
    main.window()
        .add_child(builder, rect.position, rect.size)
        .map_err(|e| e.to_string())
}

fn check_main(webview: &Webview) -> CmdResult<()> {
    if webview.label() != "main" {
        return Err("Only the main webview can control the browser".into());
    }
    Ok(())
}

fn close(active: &mut Option<Preview>) -> CmdResult<()> {
    if let Some(preview) = active {
        preview.child.hide().map_err(|e| e.to_string())?;
        preview.child.close().map_err(|e| e.to_string())?;
        *active = None;
    }
    Ok(())
}

// A full reload can tear down the main JS context before React can close the child.
pub(crate) fn on_page_load(view: &Webview, page: &tauri::webview::PageLoadPayload<'_>) {
    if view.label() == "main" && matches!(page.event(), PageLoadEvent::Started) {
        let app = view.app_handle().clone();
        tauri::async_runtime::spawn(async move {
            let state = app.state::<BrowserState>();
            let mut active = state.0.lock().await;
            let _ = close(&mut active);
        });
    }
}

#[tauri::command]
pub(crate) async fn browser_sync(
    webview: Webview,
    state: State<'_, BrowserState>,
    owner: String,
    url: String,
    revision: u64,
    bounds: Option<Bounds>,
    local_only: bool,
) -> CmdResult<()> {
    check_main(&webview)?;
    let mut active = state.0.lock().await;
    let current = active.as_ref().filter(|p| p.owner == owner);
    if current.is_some_and(|p| revision < p.revision) {
        return Ok(());
    }
    let Some(bounds) = bounds else {
        if let Some(preview) = current {
            preview.child.hide().map_err(|e| e.to_string())?;
        }
        return Ok(());
    };
    if let Some(preview) = current.filter(|p| revision == p.revision) {
        return preview
            .child
            .set_bounds(bounds.rect()?)
            .and_then(|_| preview.child.show())
            .map_err(|e| e.to_string());
    }
    // Retire the previous page even if the replacement fails validation or creation.
    close(&mut active)?;
    let child = create_child(&webview, &owner, revision, &url, local_only, bounds.rect()?)?;
    *active = Some(Preview {
        owner,
        revision,
        child,
    });
    Ok(())
}

#[tauri::command]
pub(crate) async fn browser_close(
    webview: Webview,
    state: State<'_, BrowserState>,
    owner: String,
) -> CmdResult<()> {
    check_main(&webview)?;
    let mut active = state.0.lock().await;
    if active.as_ref().is_some_and(|p| p.owner == owner) {
        close(&mut active)?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn browser_reload(
    webview: Webview,
    state: State<'_, BrowserState>,
    owner: String,
) -> CmdResult<()> {
    check_main(&webview)?;
    let active = state.0.lock().await;
    let preview = active
        .as_ref()
        .filter(|p| p.owner == owner)
        .ok_or("No active preview")?;
    preview.child.reload().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permits(raw: &str, local_only: bool) -> bool {
        let dev = Url::parse("http://localhost:1420").unwrap();
        allowed(&Url::parse(raw).unwrap(), Some(&dev), local_only)
    }

    #[test]
    fn manual_navigation_disallows_credentials_and_special_schemes() {
        assert!(permits("https://example.org/?q=a@b", false));
        for raw in [
            "http://name@example.org",
            "https://:password@example.org",
            "http://localhost:0",
            "file:///tmp/index.html",
            "javascript:void(0)",
            "data:text/html,hello",
            "tauri://localhost/index.html",
            "http://tauri.localhost/",
            "https://IPC.localhost./",
            "http://asset.localhost/",
        ] {
            assert!(!permits(raw, false), "{raw}");
        }
    }

    #[test]
    fn dev_origin_and_local_aliases_are_never_previews() {
        for raw in [
            "http://localhost:1420/index.html",
            "http://localhost.:1420",
            "http://127.1:1420",
            "http://0.0.0.0:1420",
            "http://[::ffff:127.0.0.1]:1420",
            "http://[::1]:1420",
        ] {
            assert!(!permits(raw, false), "{raw}");
            assert!(!permits(raw, true), "{raw}");
        }
    }

    #[test]
    fn agent_previews_remain_on_loopback() {
        for raw in [
            "http://localhost:5173",
            "http://127.0.0.1",
            "https://[::1]/",
        ] {
            assert!(permits(raw, true), "{raw}");
        }
        for raw in [
            "http://localhost.example.org",
            "http://0.0.0.0",
            "http://localhost@127.0.0.1",
            "https://example.org/#localhost",
        ] {
            assert!(!permits(raw, true), "{raw}");
        }
    }
}
