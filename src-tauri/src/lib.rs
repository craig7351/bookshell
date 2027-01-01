mod ai_resume;
mod buttons;
mod clipboard;
mod claude_chat;
mod config;
mod files;
mod fonts;
mod general;
mod git;
mod git_watch;
mod local_pty;
mod logger;
mod monitor;
mod serial;
mod ssh;
mod tabs;
mod telnet;
mod updater;
mod webview;
mod x11;

use dashmap::DashMap;
use std::sync::Arc;
use tauri::Manager;

pub struct AppState {
    pub sessions: Arc<DashMap<String, ssh::SessionHandle>>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    monitor::init_logger();
    monitor::install_panic_hook();

    let state = AppState {
        sessions: Arc::new(DashMap::new()),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .manage(state)
        .manage(git_watch::GitWatchState::new())
        .setup(|app| {
            monitor::log_startup(&app.package_info().version.to_string());
            monitor::attach_app(app.handle().clone());
            monitor::start_watchdog();
            if let Some(window) = app.get_webview_window("main") {
                if let Err(e) = webview::install_crash_recovery(&window) {
                    log::warn!("web process crash recovery not installed: {}", e);
                }
            }
            #[cfg(target_os = "windows")]
            {
                if let Some(window) = app.get_webview_window("main") {
                    if let Err(e) = webview::configure(&window) {
                        log::warn!("WebView2 config failed: {}", e);
                    }
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ssh::ssh_connect,
            ai_resume::ai_session_probe,
            x11::x11_probe,
            ssh::ssh_open_pty,
            local_pty::local_open_pty,
            serial::serial_list_ports,
            serial::serial_open,
            telnet::telnet_open,
            ssh::ssh_write,
            ssh::ssh_resize,
            ssh::ssh_disconnect,
            ssh::ssh_upload_file,
            config::config_list_connections,
            config::config_save_connection,
            config::config_delete_connection,
            config::config_reorder_connections,
            logger::url_open,
            updater::self_update_portable,
            buttons::buttons_list,
            buttons::buttons_save,
            buttons::buttons_import,
            buttons::buttons_delete,
            buttons::buttons_reorder,
            clipboard::clipboard_save_image,
            clipboard::clipboard_write_text,
            clipboard::clipboard_set_primary,
            clipboard::clipboard_read_text,
            monitor::system_stats,
            monitor::heartbeat,
            monitor::diag_record_stall,
            general::general_get,
            general::general_set,
            fonts::list_terminal_fonts,
            tabs::tabs_load_state,
            tabs::tabs_save_state,
            claude_chat::claude_projects,
            claude_chat::claude_sessions,
            claude_chat::claude_transcript,
            git::session_exec_capture,
            git::git_view,
            git_watch::git_watch_start,
            git_watch::git_watch_stop,
            git::git_diff,
            git::git_show,
            git::git_show_untracked,
            git::git_commit_detail,
            git::git_commit_file_diff,
            git::git_show_file_content,
            files::fs_list_dir,
            files::fs_download_file,
            files::fs_open_path,
            files::fs_pick_files,
            files::fs_pick_dir,
            files::fs_upload,
            files::fs_download,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
