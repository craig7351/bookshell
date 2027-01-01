//! Paces SSH logins per server.
//!
//! sshd's default `MaxStartups 10:30:100` starts dropping connections at
//! random once 10 are waiting to log in. Restoring a window full of tabs to
//! one host used to open them all at once and lose a few to "connection reset
//! by peer". Logins to one server now run a few at a time, and a connection
//! the server drops before the SSH handshake is retried.

use dashmap::DashMap;
use std::future::Future;
use std::io::ErrorKind;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Logins in flight per server; well under 10 so other clients fit too.
const MAX_LOGINS: usize = 4;
/// Stop queueing after this long: with a dead host each attempt holds its
/// slot until the TCP timeout, and the others must not wait for all of them.
const MAX_WAIT: Duration = Duration::from_secs(15);
#[cfg(not(test))]
const RETRY_DELAYS: [Duration; 3] =
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4)];
#[cfg(test)]
const RETRY_DELAYS: [Duration; 3] = [Duration::from_millis(5); 3];

/// Keep this until the login is finished; dropping it lets the next one in.
pub type LoginSlot = Option<OwnedSemaphorePermit>;

async fn slot(server: &str) -> LoginSlot {
    static GATES: OnceLock<DashMap<String, Arc<Semaphore>>> = OnceLock::new();
    let gate = GATES
        .get_or_init(DashMap::new)
        .entry(server.to_string())
        .or_insert_with(|| Arc::new(Semaphore::new(MAX_LOGINS)))
        .clone();
    tokio::time::timeout(MAX_WAIT, gate.acquire_owned()).await.ok()?.ok()
}

/// The server hung up on us, as opposed to refusing, timing out or failing
/// the host key check.
fn dropped_by_server(e: &russh::Error) -> bool {
    match e {
        russh::Error::IO(io) => matches!(
            io.kind(),
            ErrorKind::ConnectionReset
                | ErrorKind::ConnectionAborted
                | ErrorKind::BrokenPipe
                | ErrorKind::UnexpectedEof
        ),
        russh::Error::Disconnect | russh::Error::HUP => true,
        _ => false,
    }
}

/// Run `connect` (TCP + SSH greeting, no credentials yet) in a login slot for
/// `server`, retrying when the server drops it.
pub async fn connect<T, F, Fut>(server: &str, mut connect: F) -> Result<(T, LoginSlot), russh::Error>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, russh::Error>>,
{
    let mut delays = RETRY_DELAYS.iter();
    loop {
        let permit = slot(server).await;
        match connect().await {
            Ok(v) => return Ok((v, permit)),
            Err(e) => {
                let Some(delay) = delays.next().filter(|_| dropped_by_server(&e)) else {
                    return Err(e);
                };
                drop(permit); // let others log in while this one backs off
                log::warn!("{server} dropped the connection ({e}), retrying in {delay:?}");
                tokio::time::sleep(*delay).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn reset() -> russh::Error {
        std::io::Error::from(ErrorKind::ConnectionReset).into()
    }

    #[tokio::test]
    async fn caps_logins_per_server() {
        let (now, peak) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let tasks: Vec<_> = (0..14)
            .map(|_| {
                let (now, peak) = (now.clone(), peak.clone());
                tokio::spawn(async move {
                    let (_, slot) = connect("cap", || async { Ok(()) }).await.unwrap();
                    peak.fetch_max(now.fetch_add(1, SeqCst) + 1, SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await; // auth
                    now.fetch_sub(1, SeqCst);
                    drop(slot);
                })
            })
            .collect();
        for t in tasks {
            t.await.unwrap();
        }
        assert_eq!(peak.load(SeqCst), MAX_LOGINS);
    }

    async fn attempts(server: &str, fail: usize, err: fn() -> russh::Error) -> (bool, usize) {
        let n = AtomicUsize::new(0);
        let r = connect(server, || {
            let i = n.fetch_add(1, SeqCst);
            async move { if i < fail { Err(err()) } else { Ok(()) } }
        })
        .await;
        (r.is_ok(), n.load(SeqCst))
    }

    #[tokio::test]
    async fn retries_only_dropped_connections() {
        assert_eq!(attempts("a", 2, reset).await, (true, 3));
        assert_eq!(attempts("b", 99, reset).await, (false, 4));
        let refused = || std::io::Error::from(ErrorKind::ConnectionRefused).into();
        assert_eq!(attempts("c", 99, refused).await, (false, 1));
        assert_eq!(attempts("d", 99, || russh::Error::UnknownKey).await, (false, 1));
    }

    /// Log in 14 times at once, like restoring 14 tabs:
    /// `SSH_T=host,user,password cargo test live_burst -- --ignored --nocapture`
    #[tokio::test]
    #[ignore]
    async fn live_burst() {
        let t = std::env::var("SSH_T").unwrap();
        let t: Vec<String> = t.splitn(3, ',').map(str::to_string).collect();
        let tries = Arc::new(AtomicUsize::new(0));
        let start = std::time::Instant::now();
        let tasks: Vec<_> = (0..14)
            .map(|_| {
                let (t, tries) = (t.clone(), tries.clone());
                tokio::spawn(async move {
                    let (mut s, slot) = connect(&t[0], || {
                        tries.fetch_add(1, SeqCst);
                        russh::client::connect(
                            Arc::new(russh::client::Config::default()),
                            (t[0].as_str(), 22),
                            crate::ssh::Client { x11: None },
                        )
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                    let ok = s.authenticate_password(&t[1], &t[2]).await.map_err(|e| e.to_string())?;
                    drop(slot);
                    tokio::time::sleep(Duration::from_secs(2)).await; // stay logged in
                    Ok::<bool, String>(ok)
                })
            })
            .collect();
        let mut ok = 0;
        for t in tasks {
            match t.await.unwrap() {
                Ok(true) => ok += 1,
                other => println!("failed: {other:?}"),
            }
        }
        println!("LIVE ok={ok}/14 connects={} in {:?}", tries.load(SeqCst), start.elapsed());
        assert_eq!(ok, 14);
    }
}
