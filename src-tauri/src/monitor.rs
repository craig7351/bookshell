use log::{Level, Log, Metadata, Record};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use sysinfo::{Pid, System};
use tauri::{AppHandle, Emitter};

#[derive(serde::Serialize, Clone)]
pub struct SystemStats {
    pub rss_mb: u64,
    pub cpu_pct: f32,
}

struct MonitorState {
    sys: System,
    pid: Pid,
}

static MONITOR: OnceLock<Mutex<MonitorState>> = OnceLock::new();

/// Snapshot RSS + CPU% for the BOOKSHELL process. CPU% is delta since the
/// previous call, so the very first call returns 0; subsequent calls reflect
/// usage over the poll interval (frontend polls every 2 s).
#[tauri::command]
pub async fn system_stats() -> Result<SystemStats, String> {
    let monitor = MONITOR.get_or_init(|| {
        let pid = sysinfo::get_current_pid().unwrap_or_else(|_| Pid::from(0));
        Mutex::new(MonitorState {
            sys: System::new(),
            pid,
        })
    });
    let mut g = monitor.lock().map_err(|e| format!("lock: {}", e))?;
    let pid = g.pid;
    // Refresh ONLY our own process. refresh_all() enumerates every process on the
    // system and, on Windows, OpenProcess-es each one. Called every 2 s from the
    // frontend — on a terminal that constantly spawns short-lived processes — that
    // leaked Process handles steadily (nonpaged-pool growth → eventual freeze).
    // We only need our own RSS + CPU, so scope the refresh to our pid.
    g.sys
        .refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
    let proc = g.sys.process(pid).ok_or("process not found")?;
    Ok(SystemStats {
        rss_mb: proc.memory() / (1024 * 1024),
        cpu_pct: proc.cpu_usage(),
    })
}

#[derive(serde::Serialize, Clone)]
struct DiagEntry {
    ts_ms: i64,
    level: &'static str,
    target: String,
    message: String,
}

/// Wraps env_logger so every WARN/ERROR record also fires a Tauri event the
/// frontend status footer subscribes to. INFO/DEBUG/TRACE only go to stderr.
struct DiagLogger {
    inner: env_logger::Logger,
    app: OnceLock<AppHandle>,
}

static LOGGER: OnceLock<DiagLogger> = OnceLock::new();

impl Log for DiagLogger {
    fn enabled(&self, m: &Metadata) -> bool {
        self.inner.enabled(m)
    }
    fn log(&self, record: &Record) {
        self.inner.log(record);
        if record.level() <= Level::Warn {
            if let Some(app) = self.app.get() {
                let level = match record.level() {
                    Level::Error => "error",
                    Level::Warn => "warn",
                    _ => "info",
                };
                let entry = DiagEntry {
                    ts_ms: chrono::Local::now().timestamp_millis(),
                    level,
                    target: record.target().to_string(),
                    message: format!("{}", record.args()),
                };
                let _ = app.emit("diag://log", entry);
            }
        }
    }
    fn flush(&self) {
        self.inner.flush();
    }
}

/// Replace `env_logger::init` — built once at startup, attaches its inner
/// env_logger so stderr output keeps working. The AppHandle is plugged in
/// later via `attach_app` once Tauri has finished setup.
pub fn init_logger() {
    let inner =
        env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).build();
    let max_level = inner.filter();
    let logger = DiagLogger {
        inner,
        app: OnceLock::new(),
    };
    if LOGGER.set(logger).is_err() {
        return;
    }
    let _ = log::set_logger(LOGGER.get().unwrap());
    log::set_max_level(max_level);
}

/// Plug the AppHandle into the global logger so subsequent log records can be
/// forwarded to the frontend.
pub fn attach_app(app: AppHandle) {
    if let Some(l) = LOGGER.get() {
        let _ = l.app.set(app);
    }
}

// ──────────────────────────────────────────────────────────────────────
// Persistent debug log — the "black box" for post-mortem after a hang or
// crash. Unlike the in-app diagnostics buffer (RAM, lost on exit), this is
// a file under ~/Documents/BOOKSHELL that survives a freeze/restart. See
// debug.md for how to read it.
// ──────────────────────────────────────────────────────────────────────

/// Absolute path of the persistent debug log file.
pub fn debug_log_path() -> PathBuf {
    let dir = if let Some(dirs) = directories::UserDirs::new() {
        dirs.document_dir()
            .map(|d| d.join("BOOKSHELL"))
            .unwrap_or_else(|| PathBuf::from("BOOKSHELL"))
    } else {
        PathBuf::from("BOOKSHELL")
    };
    dir.join("bookshell-debug.log")
}

/// Append one timestamped line to the debug log. Best-effort: any IO error is
/// swallowed (we must never panic from inside the panic hook / watchdog).
pub(crate) fn append_debug(line: &str) {
    let path = debug_log_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let _ = writeln!(f, "[{}] {}", ts, line);
    }
}

/// Record an app-startup marker. Call once at launch so each session is
/// delimited in the file. `version` should be the real app version from
/// tauri.conf.json (Cargo's version is deliberately left at 0.0.1).
pub fn log_startup(version: &str) {
    let pid = std::process::id();
    append_debug(&format!("===== SESSION-START v{} pid={} =====", version, pid));
}

/// Forward Rust panics to the debug file before the process unwinds/aborts.
/// `panic = "abort"` in release still runs the hook before aborting.
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown".to_string());
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_string());
        append_debug(&format!("RUST-PANIC at {} : {}", loc, msg));
        default(info);
    }));
}

// ──────────────────────────────────────────────────────────────────────
// Heartbeat watchdog — the frontend calls `heartbeat` on a timer. A Rust
// thread checks the gap; if the frontend stops pinging (main thread frozen),
// it writes a timestamped breadcrumb to the debug file. This survives a total
// UI freeze, which the frontend's own stall detector cannot.
// ──────────────────────────────────────────────────────────────────────

// `None` until the very first heartbeat arrives — so the watchdog stays quiet
// during startup / webview cold-load instead of false-flagging the gap before
// the frontend has had a chance to ping.
static LAST_HEARTBEAT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

fn heartbeat_cell() -> &'static Mutex<Option<Instant>> {
    LAST_HEARTBEAT.get_or_init(|| Mutex::new(None))
}

/// Frontend liveness ping. Called every few seconds while the UI event loop
/// is healthy; silence implies the main thread is blocked.
#[tauri::command]
pub fn heartbeat() {
    if let Ok(mut g) = heartbeat_cell().lock() {
        *g = Some(Instant::now());
    }
}

/// Frontend-detected main-thread stall (interval drift). Persisted so a later
/// full freeze doesn't bury the lead-up evidence.
#[tauri::command]
pub fn diag_record_stall(gap_ms: u64) {
    append_debug(&format!(
        "FRONTEND-STALL main thread stalled ~{:.1}s",
        gap_ms as f64 / 1000.0
    ));
}

struct ChildMem {
    pid: u32,
    name: String,
    rss_mb: u64,
    anon_mb: u64,
}

/// RSS of the WebKit helper processes spawned by `parent` (WebKitWebProcess,
/// WebKitNetworkProcess, WebKitGPUProcess). Reads /proc directly: cheap enough
/// to run every watchdog tick, and it picks up the new web process after a
/// crash/reload without any bookkeeping.
#[cfg(target_os = "linux")]
fn webkit_children_mem(parent: u32) -> Vec<ChildMem> {
    let mut pids: Vec<u32> = Vec::new();
    // Children are listed per spawning thread, so walk every task.
    if let Ok(tasks) = std::fs::read_dir(format!("/proc/{}/task", parent)) {
        for t in tasks.flatten() {
            if let Ok(s) = std::fs::read_to_string(t.path().join("children")) {
                pids.extend(s.split_whitespace().filter_map(|p| p.parse::<u32>().ok()));
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    let mut out = Vec::new();
    for p in pids {
        let Ok(status) = std::fs::read_to_string(format!("/proc/{}/status", p)) else {
            continue;
        };
        let mut name = String::new();
        let (mut rss_kb, mut anon_kb) = (0u64, 0u64);
        for line in status.lines() {
            let kb = || {
                line.split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            if let Some(v) = line.strip_prefix("Name:") {
                name = v.trim().to_string();
            } else if line.starts_with("VmRSS:") {
                rss_kb = kb();
            } else if line.starts_with("RssAnon:") {
                anon_kb = kb();
            }
        }
        // /proc/*/status Name is truncated to 15 chars ("WebKitWebProces").
        let name = if name.starts_with("WebKitWebProc") {
            "WebKitWebProcess".to_string()
        } else if name.starts_with("WebKitNetwork") {
            "WebKitNetworkProcess".to_string()
        } else if name.starts_with("WebKitGPU") {
            "WebKitGPUProcess".to_string()
        } else {
            continue; // shells etc. are not ours to report here
        };
        out.push(ChildMem {
            pid: p,
            name,
            rss_mb: rss_kb / 1024,
            anon_mb: anon_kb / 1024,
        });
    }
    out
}

#[cfg(not(target_os = "linux"))]
fn webkit_children_mem(_parent: u32) -> Vec<ChildMem> {
    Vec::new()
}

/// Spawn the watchdog thread. Wakes every 5 s; if no heartbeat has arrived for
/// longer than `threshold`, logs one UNRESPONSIVE line (deduped) and a
/// RECOVERED line when pings resume.
///
/// The same thread also drops a periodic RSS breadcrumb into the debug log.
/// Rationale: an OOM abort (`handle_alloc_error`) bypasses the panic hook, so
/// a crash from memory exhaustion leaves no RUST-PANIC line — but a trail of
/// climbing MEM lines right before the session ends tells the story.
pub fn start_watchdog() {
    let cell = heartbeat_cell();
    std::thread::spawn(move || {
        let threshold = Duration::from_secs(10);
        // If the UI stays dead this long, assume it won't come back on its own
        // and ask the platform layer to restart the web content process
        // (Linux/WebKitGTK only; no-op elsewhere). Observed stalls that did
        // self-recover lasted up to ~3 min (v1.7.0, 2026-11-26), so wait 5 min.
        // Linux `Instant` is CLOCK_MONOTONIC, which does not advance during
        // system suspend, so sleep/wake cannot trigger this.
        let recover_after = Duration::from_secs(300);
        let mut outage = false;
        let mut recovery_attempted = false;
        // RSS breadcrumb state: log every 60 s, or immediately on a big jump.
        let mut sys = System::new();
        let pid = sysinfo::get_current_pid().unwrap_or_else(|_| Pid::from(0));
        // Backdate so the first iteration logs immediately. Must use checked_sub:
        // on Windows `Instant` counts from boot, so a plain `-` overflows (panics)
        // when system uptime is < 3600 s (i.e. shortly after a reboot).
        let now = Instant::now();
        let mut last_mem_log = now
            .checked_sub(Duration::from_secs(3600))
            .unwrap_or(now);
        let mut last_rss_mb: u64 = 0;
        let mut last_web_mb: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_secs(5));

            // — memory breadcrumb —
            sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
            if let Some(proc) = sys.process(pid) {
                let rss_mb = proc.memory() / (1024 * 1024);
                let jumped = rss_mb > last_rss_mb.saturating_add(256); // +256MB spike
                // WebKit child processes (Linux only). The web content process
                // is where the JS heap / DOM / xterm buffers live, and it is
                // the one that froze and crashed in the field — the main
                // process RSS above stays flat while it grows to GBs.
                let children = webkit_children_mem(pid.as_u32());
                let web_mb = children
                    .iter()
                    .filter(|c| c.name == "WebKitWebProcess")
                    .map(|c| c.rss_mb)
                    .sum::<u64>();
                let web_jumped = web_mb > last_web_mb.saturating_add(256);
                if jumped || web_jumped || last_mem_log.elapsed() >= Duration::from_secs(60) {
                    let mut extra = String::new();
                    for c in &children {
                        let label = match c.name.as_str() {
                            "WebKitWebProcess" => "web",
                            "WebKitNetworkProcess" => "net",
                            _ => "gpu",
                        };
                        extra.push_str(&format!(
                            " {}[{}]={} MB (anon {} MB)",
                            label, c.pid, c.rss_mb, c.anon_mb
                        ));
                    }
                    append_debug(&format!(
                        "MEM rss={} MB{}{}",
                        rss_mb,
                        extra,
                        if jumped || web_jumped { " (spike)" } else { "" }
                    ));
                    last_mem_log = Instant::now();
                    last_rss_mb = rss_mb;
                    last_web_mb = web_mb;
                }
            }
            // No heartbeat seen yet → frontend still loading, stay quiet.
            let Some(gap) = cell.lock().ok().and_then(|g| *g).map(|t| t.elapsed()) else {
                continue;
            };
            if gap > threshold {
                if !outage {
                    append_debug(&format!(
                        "FRONTEND-UNRESPONSIVE no heartbeat for {:.1}s (UI likely frozen; \
                         if you just woke the machine from sleep this may be a false positive)",
                        gap.as_secs_f64()
                    ));
                    outage = true;
                }
                if !recovery_attempted && gap > recover_after {
                    recovery_attempted = true;
                    append_debug(&format!(
                        "FRONTEND-RECOVERY no heartbeat for {:.1}s, restarting web process",
                        gap.as_secs_f64()
                    ));
                    crate::webview::restart_web_process();
                }
            } else if outage {
                append_debug("FRONTEND-RECOVERED heartbeat resumed");
                outage = false;
                recovery_attempted = false;
            }
        }
    });
}
