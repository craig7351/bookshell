use crate::ssh::{Cmd, SessionHandle};
use crate::AppState;
use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex as StdMutex};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{mpsc, Mutex};
use uuid::Uuid;

#[cfg(target_os = "windows")]
fn default_shell() -> String {
    "powershell.exe".to_string()
}
#[cfg(not(target_os = "windows"))]
fn default_shell() -> String {
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string())
}

fn expand_tilde<S: AsRef<str>>(s: S) -> String {
    let s = s.as_ref();
    if s == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return home;
        }
    } else if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{}/{}", home.trim_end_matches('/'), rest);
        }
    }
    s.to_string()
}

/// Whether to start the shell as a login shell. Apps launched from Finder get a
/// bare PATH, so (like Terminal.app) let the shell read the login profile. Only
/// for a plain shell with no arguments: custom commands run as the user typed.
#[cfg(any(target_os = "macos", test))]
fn wants_login_flag(program: &str, args: &[String]) -> bool {
    let name = program.rsplit('/').next().unwrap_or(program);
    args.is_empty() && matches!(name, "zsh" | "bash" | "fish")
}

/// UTF-8 `LANG` for an AppleLocale value such as `zh_TW` or
/// `zh-Hant_TW@calendar=roc`, falling back when the system has no such locale.
#[cfg(any(target_os = "macos", test))]
fn utf8_lang(apple_locale: &str, exists: impl Fn(&str) -> bool) -> String {
    let base = apple_locale.trim().split('@').next().unwrap_or("");
    let mut parts = base.split(['_', '-']);
    let lang = parts.next().unwrap_or("");
    let region = parts.last().unwrap_or("");
    let candidate = format!("{lang}_{region}.UTF-8");
    if !lang.is_empty() && !region.is_empty() && exists(&candidate) {
        candidate
    } else {
        "en_US.UTF-8".to_string()
    }
}

/// A Finder-launched app has no locale at all, which leaves the shell in the
/// "C" charset and garbles non-ASCII text. An inherited setting wins.
#[cfg(target_os = "macos")]
fn set_macos_locale(builder: &mut CommandBuilder) {
    let has_locale = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()));
    if has_locale {
        return;
    }
    let apple_locale = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLocale"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let lang = utf8_lang(&apple_locale, |name| {
        std::path::Path::new("/usr/share/locale").join(name).exists()
    });
    builder.env("LANG", lang);
}

/// Spawn a local interactive shell on a fresh PTY. The session shows up in
/// the same `state.sessions` map as SSH PTYs and is driven by ssh_write /
/// ssh_resize / ssh_disconnect, so the frontend treats it identically.
#[tauri::command]
pub async fn local_open_pty(
    app: AppHandle,
    state: State<'_, AppState>,
    shell: Option<String>,
    cwd: Option<String>,
    cols: u32,
    rows: u32,
) -> Result<String, String> {
    let session_id = Uuid::new_v4().to_string();
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: rows as u16,
            cols: cols as u16,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| format!("openpty: {}", e))?;

    let shell_field = shell
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(default_shell);

    // Whitespace-split the shell field into program + args so users can
    // type things like `screen.sh 2` or `~/.local/bin/wrap.sh foo`. Tilde
    // is expanded against $HOME — portable_pty hands the path straight to
    // the OS exec, which doesn't do any shell expansion.
    let mut parts = shell_field.split_whitespace();
    let program_raw = parts.next().unwrap_or("");
    let program = expand_tilde(program_raw);
    let args: Vec<String> = parts.map(expand_tilde).collect();

    let mut builder = CommandBuilder::new(&program);
    for arg in &args {
        builder.arg(arg);
    }
    #[cfg(target_os = "macos")]
    {
        if wants_login_flag(&program, &args) {
            builder.arg("-l");
        }
        set_macos_locale(&mut builder);
    }
    if let Some(d) = cwd.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        builder.cwd(expand_tilde(d));
    }
    // Forward TERM so colors etc. work like a normal terminal.
    builder.env("TERM", "xterm-256color");

    // GUI-launched apps inherit a stripped-down PATH that doesn't include
    // user bin dirs, so `screen.sh` style entries can't be resolved. Prepend
    // ~/.local/bin and ~/bin if they aren't already in PATH.
    #[cfg(not(target_os = "windows"))]
    if let Ok(home) = std::env::var("HOME") {
        let current = std::env::var("PATH").unwrap_or_default();
        let extras = [format!("{}/.local/bin", home), format!("{}/bin", home)];
        let missing: Vec<&str> = extras
            .iter()
            .map(String::as_str)
            .filter(|e| !current.split(':').any(|p| p == *e))
            .collect();
        if !missing.is_empty() {
            let mut new_path = missing.join(":");
            if !current.is_empty() {
                new_path.push(':');
                new_path.push_str(&current);
            }
            builder.env("PATH", new_path);
        }
    }

    let child = pair
        .slave
        .spawn_command(builder)
        .map_err(|e| format!("spawn {}: {}", program, e))?;
    drop(pair.slave);

    let master = Arc::new(StdMutex::new(pair.master));
    let reader = master
        .lock()
        .unwrap()
        .try_clone_reader()
        .map_err(|e| format!("clone reader: {}", e))?;
    let writer = master
        .lock()
        .unwrap()
        .take_writer()
        .map_err(|e| format!("take writer: {}", e))?;

    let (cmd_tx, mut cmd_rx) = mpsc::channel::<Cmd>(64);
    let data_event = format!("ssh://data/{}", session_id);
    let close_event = format!("ssh://close/{}", session_id);

    // Reader: blocking read in a dedicated OS thread. Bytes go through the same
    // base64 + 16ms coalescer the SSH path uses (ssh::spawn_output_coalescer) so
    // a flood of local output can't saturate the webview main thread. Dropping
    // `out_tx` when the loop ends flushes the tail and stops the coalescer.
    let out_tx = crate::ssh::spawn_output_coalescer(app.clone(), data_event);
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    // Writer + cmd handler. Writer is sync; PTY writes are tiny so we don't
    // bother spawn_blocking each one.
    let writer = Arc::new(StdMutex::new(writer));
    let writer_for_task = writer.clone();
    let master_for_task = master.clone();

    let app_for_close = app.clone();
    let session_id_clone = session_id.clone();
    let sessions_clone = state.sessions.clone();

    // We need `child` to be Send. portable-pty's Box<dyn Child + Send + Sync> is.
    let child_arc: Arc<Mutex<Box<dyn portable_pty::Child + Send + Sync>>> =
        Arc::new(Mutex::new(child as _));
    let child_for_task = child_arc.clone();

    tokio::spawn(async move {
        let close_reason = run_local(
            &mut cmd_rx,
            writer_for_task,
            master_for_task,
            child_for_task,
        )
        .await;
        sessions_clone.remove(&session_id_clone);
        let _ = app_for_close.emit(&close_event, close_reason);
    });

    // Watcher: when the child exits on its own (user typed `exit`, etc.),
    // tear the session down so the frontend learns about it.
    let cmd_tx_for_watcher = cmd_tx.clone();
    let child_for_watcher = child_arc.clone();
    std::thread::spawn(move || {
        // Acquiring the std::sync lock would be racy with the async task; use
        // a small poll loop on try_wait via tokio handle.
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            // Use try_lock; if busy, retry.
            if let Ok(mut g) = child_for_watcher.try_lock() {
                match g.try_wait() {
                    Ok(Some(_status)) => {
                        let _ = cmd_tx_for_watcher.try_send(Cmd::Close);
                        break;
                    }
                    Ok(None) => continue,
                    Err(_) => break,
                }
            }
        }
    });
    // The watcher thread captures `child_arc.clone()`; drop our local
    // reference here so only the runtime tasks keep it alive.
    drop(child_arc);

    let handle = SessionHandle {
        tx: cmd_tx,
        transport: crate::ssh::Transport::Local,
        session: None,
        is_primary: true,
    };
    state.sessions.insert(session_id.clone(), handle);

    // Master and writer kept alive via Arc captures inside tasks.
    let _ = master;
    let _ = writer;

    Ok(session_id)
}

async fn run_local(
    cmd_rx: &mut mpsc::Receiver<Cmd>,
    writer: Arc<StdMutex<Box<dyn Write + Send>>>,
    master: Arc<StdMutex<Box<dyn portable_pty::MasterPty + Send>>>,
    child: Arc<Mutex<Box<dyn portable_pty::Child + Send + Sync>>>,
) -> String {
    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            Cmd::Write(bytes) => {
                if let Ok(mut w) = writer.lock() {
                    if w.write_all(&bytes).is_err() {
                        return "write error".into();
                    }
                    let _ = w.flush();
                }
            }
            Cmd::Resize(cols, rows) => {
                if let Ok(m) = master.lock() {
                    let _ = m.resize(PtySize {
                        rows: rows as u16,
                        cols: cols as u16,
                        pixel_width: 0,
                        pixel_height: 0,
                    });
                }
            }
            Cmd::Close => {
                let mut g = child.lock().await;
                let _ = g.kill();
                return "closed by client".into();
            }
        }
    }
    "channel ended".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_flag_only_for_plain_shells() {
        assert!(wants_login_flag("/bin/zsh", &[]));
        assert!(wants_login_flag("bash", &[]));
        assert!(!wants_login_flag("/bin/zsh", &["-c".to_string()]));
        assert!(!wants_login_flag("/Users/me/bin/screen.sh", &[]));
    }

    #[test]
    fn lang_from_apple_locale() {
        let has = |n: &str| n == "zh_TW.UTF-8";
        assert_eq!(utf8_lang("zh_TW\n", has), "zh_TW.UTF-8");
        assert_eq!(utf8_lang("zh-Hant_TW@calendar=roc", has), "zh_TW.UTF-8");
        assert_eq!(utf8_lang("en_TW", has), "en_US.UTF-8");
        assert_eq!(utf8_lang("", has), "en_US.UTF-8");
    }
}
