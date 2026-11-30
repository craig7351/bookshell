#[cfg(target_os = "windows")]
pub fn configure(window: &tauri::WebviewWindow) -> Result<(), String> {
    use std::sync::{Arc, Mutex};
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows::core::Interface;

    let inner_err: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let inner_err_clone = inner_err.clone();

    window
        .with_webview(move |webview| {
            let mut slot = inner_err_clone.lock().unwrap();
            unsafe {
                let core = match webview.controller().CoreWebView2() {
                    Ok(c) => c,
                    Err(e) => {
                        *slot = Some(format!("CoreWebView2: {:?}", e));
                        return;
                    }
                };
                let settings = match core.Settings() {
                    Ok(s) => s,
                    Err(e) => {
                        *slot = Some(format!("Settings: {:?}", e));
                        return;
                    }
                };
                let s3: ICoreWebView2Settings3 = match settings.cast() {
                    Ok(s) => s,
                    Err(e) => {
                        *slot = Some(format!("cast Settings3: {:?}", e));
                        return;
                    }
                };
                if let Err(e) = s3.SetAreBrowserAcceleratorKeysEnabled(false) {
                    *slot = Some(format!("SetAreBrowserAcceleratorKeysEnabled: {:?}", e));
                }
            }
        })
        .map_err(|e| format!("with_webview: {:?}", e))?;

    if let Some(e) = inner_err.lock().unwrap().take() {
        return Err(e);
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn configure(_window: &tauri::WebviewWindow) -> Result<(), String> {
    Ok(())
}

// ──────────────────────────────────────────────────────────────────────
// Web process crash recovery (Linux / WebKitGTK).
//
// WebKitGTK renders the UI in a separate WebKitWebProcess. If that process
// dies (crash, OOM kill, or WebKit's own watchdog aborting a hung process),
// the window just freezes on its last frame: nothing reloads it, while the
// Rust backend keeps running with every PTY/SSH session still open. We hook
// `web-process-terminated`, close the orphaned backend sessions, and reload
// the page so the frontend restores tabs and reconnects them.
// ──────────────────────────────────────────────────────────────────────

/// More than `CRASH_LOOP_MAX` terminations within `CRASH_LOOP_WINDOW` means the
/// page crashes on load; stop reloading so we don't tear down every backend
/// session in an endless loop.
#[cfg(target_os = "linux")]
const CRASH_LOOP_MAX: usize = 3;
#[cfg(target_os = "linux")]
const CRASH_LOOP_WINDOW: std::time::Duration = std::time::Duration::from_secs(60);

#[cfg(target_os = "linux")]
static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

#[cfg(target_os = "linux")]
pub fn install_crash_recovery(window: &tauri::WebviewWindow) -> Result<(), String> {
    use tauri::Manager;
    use webkit2gtk::WebViewExt;

    let app = window.app_handle().clone();
    let _ = APP.set(app.clone());
    // Crash-loop guard: timestamps of recent terminations.
    let recent: std::sync::Mutex<Vec<std::time::Instant>> = std::sync::Mutex::new(Vec::new());
    window
        .with_webview(move |pv| {
            pv.inner().connect_web_process_terminated(move |wv, reason| {
                {
                    let now = std::time::Instant::now();
                    let mut r = recent.lock().unwrap_or_else(|e| e.into_inner());
                    r.retain(|t| now.duration_since(*t) < CRASH_LOOP_WINDOW);
                    r.push(now);
                    if r.len() > CRASH_LOOP_MAX {
                        crate::monitor::append_debug(&format!(
                            "WEBPROCESS-TERMINATED reason={:?}; {} crashes within {}s, NOT reloading (crash loop)",
                            reason,
                            r.len(),
                            CRASH_LOOP_WINDOW.as_secs()
                        ));
                        log::error!("WebKit web process crash loop; giving up on reload");
                        return;
                    }
                }
                let state = app.state::<crate::AppState>();
                let closed = crate::ssh::close_all_sessions(&state);
                app.state::<crate::git_watch::GitWatchState>().abort_all();
                crate::monitor::append_debug(&format!(
                    "WEBPROCESS-TERMINATED reason={:?}; closed {} backend session(s), reloading UI",
                    reason, closed
                ));
                log::error!("WebKit web process terminated ({:?}); reloading UI", reason);
                wv.reload();
            });
        })
        .map_err(|e| format!("with_webview: {:?}", e))
}

#[cfg(not(target_os = "linux"))]
pub fn install_crash_recovery(_window: &tauri::WebviewWindow) -> Result<(), String> {
    Ok(())
}

/// Kill the web content process of the main window so the
/// `web-process-terminated` handler reloads it. Called by the heartbeat
/// watchdog when the UI has been frozen for a long time. Safe to call from any
/// thread: `with_webview` dispatches to the GTK main thread.
#[cfg(target_os = "linux")]
pub fn restart_web_process() {
    use tauri::Manager;
    use webkit2gtk::WebViewExt;

    let Some(window) = APP.get().and_then(|a| a.get_webview_window("main")) else {
        return;
    };
    if let Err(e) = window.with_webview(|pv| pv.inner().terminate_web_process()) {
        crate::monitor::append_debug(&format!("FRONTEND-RECOVERY failed: {:?}", e));
    }
}

#[cfg(not(target_os = "linux"))]
pub fn restart_web_process() {}
