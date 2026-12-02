//! SSH X11 forwarding.
//!
//! When a connection has X11 enabled, `ssh_connect` asks the server for X11
//! forwarding with a random *fake* MIT-MAGIC-COOKIE-1. sshd then sets
//! `DISPLAY=localhost:10.0` in the remote shell, and every X client started
//! there (gedit, xeyes, …) opens an `x11` channel back to us. For each channel
//! we check the fake cookie, swap in the local X server's real credentials
//! (none on Windows/VcXsrv), and pipe bytes to the local X server. The real
//! cookie never leaves this machine — same model as OpenSSH.
//!
//! BOOKSHELL does not ship an X server: on Windows the user installs VcXsrv
//! (or any X server) themselves. If none is reachable we print a hint into the
//! terminal instead of failing silently.

use russh::client::Msg;
use russh::Channel;
use std::sync::Arc;
use std::time::Duration;
use tauri::AppHandle;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const COOKIE_PROTO: &str = "MIT-MAGIC-COOKIE-1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Per-SSH-connection X11 state, owned by the russh client handler.
pub struct X11Ctx {
    app: AppHandle,
    /// Primary session id; hints are written to its terminal.
    session_id: String,
    fake_cookie: [u8; 16],
}

impl X11Ctx {
    pub fn new(app: AppHandle, session_id: String) -> Self {
        Self {
            app,
            session_id,
            fake_cookie: *uuid::Uuid::new_v4().as_bytes(),
        }
    }

    pub fn proto(&self) -> &'static str {
        COOKIE_PROTO
    }

    pub fn fake_cookie_hex(&self) -> String {
        hex_encode(&self.fake_cookie)
    }

    fn print(&self, text: &str) {
        crate::ssh::emit_b64(
            &self.app,
            &format!("ssh://data/{}", self.session_id),
            text.as_bytes(),
        );
    }
}

trait XStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> XStream for T {}

/// The local display to forward to: `$DISPLAY`, else the platform default
/// (`127.0.0.1:0` on Windows = VcXsrv's default, `:0` elsewhere).
fn local_display() -> String {
    match std::env::var("DISPLAY") {
        Ok(d) if !d.trim().is_empty() => d.trim().to_string(),
        _ if cfg!(windows) => "127.0.0.1:0".into(),
        _ => ":0".into(),
    }
}

/// Split `host:N[.S]` into (host, N). Empty host / `unix` means local socket.
fn parse_display(display: &str) -> Option<(String, u32)> {
    let (host, rest) = display.rsplit_once(':')?;
    let num = rest.split('.').next()?.parse().ok()?;
    Some((host.to_string(), num))
}

async fn connect_local(display: &str) -> std::io::Result<Box<dyn XStream>> {
    let (host, num) = parse_display(display).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad DISPLAY value")
    })?;

    #[cfg(unix)]
    if host.is_empty() || host == "unix" {
        let path = format!("/tmp/.X11-unix/X{}", num);
        let s = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::UnixStream::connect(path))
            .await
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"))??;
        return Ok(Box::new(s));
    }

    let host = if host.is_empty() || host == "unix" { "127.0.0.1".to_string() } else { host };
    let port = 6000u16.checked_add(num as u16).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "display number too large")
    })?;
    let s = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "timed out"))??;
    let _ = s.set_nodelay(true);
    Ok(Box::new(s))
}

/// Real credentials for the local display: `(protocol name, data)`.
/// Unix: first entry of `xauth list <display>`. Windows: none — VcXsrv
/// started without `-auth` allows connections from localhost.
async fn local_auth(display: &str) -> (Vec<u8>, Vec<u8>) {
    #[cfg(unix)]
    {
        if let Ok(out) = tokio::process::Command::new("xauth")
            .arg("list")
            .arg(display)
            .output()
            .await
        {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() == 3 && parts[1] == COOKIE_PROTO {
                    if let Some(data) = hex_decode(parts[2]) {
                        return (COOKIE_PROTO.as_bytes().to_vec(), data);
                    }
                }
            }
        }
    }
    let _ = display;
    (Vec::new(), Vec::new())
}

fn missing_server_hint(display: &str, err: &std::io::Error) -> String {
    let install = if cfg!(windows) {
        "\r\n  Install and start an X server, e.g. VcXsrv: https://sourceforge.net/projects/vcxsrv/\
         \r\n  (run XLaunch -> \"Multiple windows\" -> display number 0), then try again."
    } else {
        "\r\n  Make sure a local X server is running and DISPLAY is set."
    };
    format!(
        "\r\n\x1b[33m[bookshell] X11: no local X server at {} ({}).{}\x1b[0m\r\n",
        display, err, install
    )
}

/// Bridge one server-opened `x11` channel to the local X server.
pub async fn handle_channel(ctx: Arc<X11Ctx>, channel: Channel<Msg>) {
    let mut remote = channel.into_stream();

    // X11 connection setup: byte-order(1) pad(1) major(2) minor(2)
    // auth-name-len(2) auth-data-len(2) pad(2), then name and data, each
    // padded to 4 bytes. Lengths use the byte order from the first byte.
    let mut hdr = [0u8; 12];
    if remote.read_exact(&mut hdr).await.is_err() {
        return;
    }
    let le = match hdr[0] {
        b'l' => true,
        b'B' => false,
        _ => {
            log::warn!("x11: bad byte-order marker {:#x}", hdr[0]);
            let _ = remote.shutdown().await;
            return;
        }
    };
    let get16 = |i: usize| {
        let b = [hdr[i], hdr[i + 1]];
        (if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) }) as usize
    };
    let put16 = |v: usize| {
        let v = v as u16;
        if le { v.to_le_bytes() } else { v.to_be_bytes() }
    };
    let (n, d) = (get16(6), get16(8));
    let mut rest = vec![0u8; pad4(n) + pad4(d)];
    if remote.read_exact(&mut rest).await.is_err() {
        return;
    }
    let name = &rest[..n];
    let data = &rest[pad4(n)..pad4(n) + d];
    if name != COOKIE_PROTO.as_bytes() || data != ctx.fake_cookie {
        log::warn!("x11: rejected connection with wrong auth cookie");
        let _ = remote.shutdown().await;
        return;
    }

    let display = local_display();
    let mut local = match connect_local(&display).await {
        Ok(s) => s,
        Err(e) => {
            log::warn!("x11: connect {} failed: {}", display, e);
            ctx.print(&missing_server_hint(&display, &e));
            let _ = remote.shutdown().await;
            return;
        }
    };

    let (real_name, real_data) = local_auth(&display).await;
    let mut setup = Vec::with_capacity(12 + pad4(real_name.len()) + pad4(real_data.len()));
    setup.extend_from_slice(&hdr[..6]);
    setup.extend_from_slice(&put16(real_name.len()));
    setup.extend_from_slice(&put16(real_data.len()));
    setup.extend_from_slice(&[0, 0]);
    setup.extend_from_slice(&real_name);
    setup.resize(12 + pad4(real_name.len()), 0);
    setup.extend_from_slice(&real_data);
    setup.resize(12 + pad4(real_name.len()) + pad4(real_data.len()), 0);
    if local.write_all(&setup).await.is_err() {
        let _ = remote.shutdown().await;
        return;
    }

    if let Err(e) = tokio::io::copy_bidirectional(&mut remote, &mut local).await {
        log::debug!("x11: stream ended: {}", e);
    }
    let _ = remote.shutdown().await;
}

/// Check whether a local X server is reachable. Returns a terminal-ready
/// hint when it is not, `None` when it is.
#[tauri::command]
pub async fn x11_probe() -> Option<String> {
    let display = local_display();
    match connect_local(&display).await {
        Ok(_) => None,
        Err(e) => Some(missing_server_hint(&display, &e)),
    }
}

fn pad4(n: usize) -> usize {
    (n + 3) & !3
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{:02x}", b)).collect()
}

#[cfg(unix)]
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_displays() {
        assert_eq!(parse_display(":0"), Some((String::new(), 0)));
        assert_eq!(parse_display("127.0.0.1:0.0"), Some(("127.0.0.1".into(), 0)));
        assert_eq!(parse_display("localhost:10.0"), Some(("localhost".into(), 10)));
        assert_eq!(parse_display("nonsense"), None);
    }

    #[test]
    fn pads_to_four() {
        assert_eq!(pad4(0), 0);
        assert_eq!(pad4(18), 20);
        assert_eq!(pad4(16), 16);
    }
}
