use std::fs;
use std::io::BufWriter;
use std::sync::OnceLock;
use std::sync::mpsc;

use arboard::{Clipboard, ImageData};
use uuid::Uuid;

// Persistent clipboard worker: holds a Clipboard instance alive so X11 keeps
// responding to SelectionRequest events. Without this, Clipboard drops at the
// end of each command → X11 releases ownership → clipboard content is lost.
enum ClipboardWrite {
    /// The regular CLIPBOARD selection (Ctrl+C / Ctrl+V).
    Clipboard(String),
    /// X11 PRIMARY selection (select-to-copy, middle-click paste). Linux only.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Primary(String),
}

struct ClipboardWorker {
    tx: mpsc::SyncSender<ClipboardWrite>,
}

static CLIPBOARD_WORKER: OnceLock<ClipboardWorker> = OnceLock::new();

fn get_clipboard_worker() -> &'static ClipboardWorker {
    CLIPBOARD_WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<ClipboardWrite>(4);
        std::thread::Builder::new()
            .name("clipboard-writer".into())
            .spawn(move || {
                let mut cb = match Clipboard::new() {
                    Ok(c) => c,
                    Err(e) => {
                        log::error!("clipboard worker init failed: {e}");
                        return;
                    }
                };
                while let Ok(msg) = rx.recv() {
                    let res = match msg {
                        ClipboardWrite::Clipboard(text) => cb.set_text(&text),
                        #[cfg(target_os = "linux")]
                        ClipboardWrite::Primary(text) => {
                            use arboard::{LinuxClipboardKind, SetExtLinux};
                            cb.set().clipboard(LinuxClipboardKind::Primary).text(text)
                        }
                        #[cfg(not(target_os = "linux"))]
                        ClipboardWrite::Primary(_) => Ok(()),
                    };
                    if let Err(e) = res {
                        log::warn!("clipboard set_text failed: {e}");
                    }
                }
            })
            .ok();
        ClipboardWorker { tx }
    })
}

/// Write plain text to the system clipboard via a persistent arboard worker
/// thread. Avoids WebKitGTK clipboard API hangs and X11 focus-stealing from
/// repeated Clipboard::new() calls.
#[tauri::command]
pub fn clipboard_write_text(text: String) -> Result<(), String> {
    get_clipboard_worker()
        .tx
        .send(ClipboardWrite::Clipboard(text))
        .map_err(|e| format!("clipboard write: {e}"))
}

/// Set the X11 PRIMARY selection to plain text (Linux; no-op elsewhere).
/// Replaces xterm's own Linux behaviour of selecting the text inside its
/// helper textarea, which made WebKitGTK publish PRIMARY as text/html
/// wrapping the whole app's markup — clipboard bridges (Barrier) forwarded
/// that HTML and apps like Teams pasted it as garbage.
#[tauri::command]
pub fn clipboard_set_primary(text: String) -> Result<(), String> {
    get_clipboard_worker()
        .tx
        .send(ClipboardWrite::Primary(text))
        .map_err(|e| format!("clipboard primary write: {e}"))
}

/// Read plain text from the system clipboard. Returns None when empty.
///
/// Reads run off the main thread (`async`). A plain sync command runs on the
/// GTK main loop, and when this process itself owns CLIPBOARD (WebKit wrote
/// it) the X11 owner that has to answer arboard's request is that same, now
/// blocked, main loop: every read waited out arboard's timeout and froze the
/// whole UI for seconds per paste, then pasted nothing.
#[tauri::command(async)]
pub fn clipboard_read_text() -> Result<Option<String>, String> {
    let mut cb = Clipboard::new().map_err(|e| format!("clipboard open: {e}"))?;
    match cb.get_text() {
        Ok(t) if !t.is_empty() => Ok(Some(t)),
        _ => Ok(None),
    }
}

/// Read the system clipboard. If it contains a usable image and no text takes
/// priority, encode it as PNG into the OS temp dir and return the absolute
/// path. If the clipboard holds text (even alongside an image), return None
/// so the caller can fall back to a normal text paste. Runs off the main
/// thread for the same reason as `clipboard_read_text`.
#[tauri::command(async)]
pub fn clipboard_save_image() -> Result<Option<String>, String> {
    let mut cb = Clipboard::new().map_err(|e| format!("clipboard open: {e}"))?;

    if let Ok(text) = cb.get_text() {
        if !text.is_empty() {
            return Ok(None);
        }
    }

    let img: ImageData = match cb.get_image() {
        Ok(i) => i,
        Err(_) => return Ok(None),
    };

    let dir = std::env::temp_dir().join("bookshell-clipboard");
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;

    let path = dir.join(format!("clip-{}.png", Uuid::new_v4()));
    let file = fs::File::create(&path).map_err(|e| format!("create {}: {e}", path.display()))?;
    let w = BufWriter::new(file);

    let mut encoder = png::Encoder::new(w, img.width as u32, img.height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| format!("png header: {e}"))?;
    writer
        .write_image_data(&img.bytes)
        .map_err(|e| format!("png encode: {e}"))?;

    Ok(Some(path.to_string_lossy().into_owned()))
}
