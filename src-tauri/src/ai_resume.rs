//! Find the Claude Code session running inside an SSH tab, so the tab can
//! `claude --resume` it after a crash / restart.
//!
//! Claude Code keeps one `~/.claude/sessions/<pid>.json` per live process with
//! its `sessionId` and `cwd`. We probe over a side exec channel on the tab's
//! own SSH connection (nothing is typed into the visible terminal) and keep
//! only the Claude processes that descend from the same per-connection `sshd`
//! process as the probe itself. Each tab has its own SSH connection, so that
//! pins the session to the tab without any sshd `AcceptEnv` setup. A Claude
//! running under tmux/screen descends from their server instead and is left
//! out on purpose: it survives the disconnect and needs no resume.

use crate::ssh;
use crate::AppState;
use serde::Serialize;
use tauri::State;

/// POSIX sh, no single quotes (it is wrapped in '...'). For every matching
/// session prints its JSON file on one line, then `ARGV ` + the process argv
/// joined by 0x1f.
const PROBE: &str = r#"
ppid() { while read -r k v _; do [ "$k" = PPid: ] && { echo "$v"; return; }; done < "/proc/$1/status"; } 2>/dev/null
conn() {
  p=$1
  while [ -n "$p" ] && [ "$p" -gt 1 ] 2>/dev/null; do
    c=$(cat "/proc/$p/comm" 2>/dev/null)
    case $c in sshd*) echo "$p"; return;; esac
    p=$(ppid "$p")
  done
}
me=$(conn $$)
[ -n "$me" ] || exit 0
for f in "$HOME"/.claude/sessions/*.json; do
  [ -f "$f" ] || continue
  pid=${f##*/}; pid=${pid%.json}
  case $pid in ""|*[!0-9]*) continue;; esac
  [ "$(conn "$pid")" = "$me" ] || continue
  tr -d "\n" < "$f"; echo
  printf "ARGV "; tr "\000\n" "\037 " < "/proc/$pid/cmdline"; echo
done
exit 0
"#;

#[derive(Debug, Clone, Serialize)]
pub struct AiSessionInfo {
    pub session_id: String,
    pub cwd: String,
    pub name: Option<String>,
    /// The flags Claude was started with, minus the ones that pick a session
    /// or send a prompt (see `resume_args`), to pass again on resume.
    pub args: Vec<String>,
}

/// Flags that take no value, so a bare word after them is a prompt.
const BOOL_FLAGS: &[&str] = &[
    "--dangerously-skip-permissions",
    "--allow-dangerously-skip-permissions",
    "--verbose",
    "--ide",
    "--strict-mcp-config",
    "--chrome",
    "--no-chrome",
    "-d",
    "--debug",
    "--mcp-debug",
    "--disable-slash-commands",
];
/// Dropped: the resume picks the session itself, and these would fight it.
const DROP_FLAGS: &[&str] = &["-c", "--continue", "-p", "--print", "--fork-session"];
/// Dropped together with their value.
const DROP_VALUE_FLAGS: &[&str] = &["-r", "--resume", "--session-id"];

/// Claude's argv → the flags to pass again with `--resume`. Positional words
/// (an initial prompt) are dropped so resuming never re-sends it.
fn resume_args(argv: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 1; // argv[0] is the binary; the resume always runs `claude`
    while i < argv.len() {
        let a = argv[i].as_str();
        i += 1;
        if a == "--" {
            break; // the rest is positional
        }
        let takes_value_next = |i: usize| argv.get(i).is_some_and(|n| !n.starts_with('-'));
        let name = a.split('=').next().unwrap_or(a);
        if DROP_FLAGS.contains(&a) {
            continue;
        }
        if DROP_VALUE_FLAGS.contains(&name) {
            if !a.contains('=') && takes_value_next(i) {
                i += 1;
            }
            continue;
        }
        if !a.starts_with('-') || a == "-" {
            continue; // positional: the initial prompt
        }
        out.push(a.to_string());
        if !a.contains('=') && !BOOL_FLAGS.contains(&a) && takes_value_next(i) {
            out.push(argv[i].clone());
            i += 1;
        }
    }
    out
}

fn parse(stdout: &str) -> Option<AiSessionInfo> {
    // Pair each JSON line with the ARGV line that follows it.
    let mut entries: Vec<(serde_json::Value, Vec<String>)> = Vec::new();
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("ARGV ") {
            if let Some(last) = entries.last_mut() {
                last.1 = rest
                    .trim_end_matches('\u{1f}')
                    .split('\u{1f}')
                    .map(str::to_string)
                    .collect();
            }
        } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(line.trim()) {
            entries.push((v, Vec::new()));
        }
    }
    entries
        .into_iter()
        .filter_map(|(v, argv)| {
            let session_id = v.get("sessionId")?.as_str()?.to_string();
            let cwd = v.get("cwd")?.as_str()?.to_string();
            // Only interactive CLI sessions can be resumed in a terminal.
            if v.get("kind").and_then(|k| k.as_str()).is_some_and(|k| k != "interactive") {
                return None;
            }
            let updated = v
                .get("updatedAt")
                .or_else(|| v.get("startedAt"))
                .and_then(|t| t.as_u64())
                .unwrap_or(0);
            let name = v.get("name").and_then(|n| n.as_str()).map(str::to_string);
            let args = resume_args(&argv);
            Some((updated, AiSessionInfo { session_id, cwd, name, args }))
        })
        // Several Claudes in one tab (nested): the most recently active wins.
        .max_by_key(|(updated, _)| *updated)
        .map(|(_, info)| info)
}

/// The Claude Code session currently running in this SSH tab, if any.
#[tauri::command]
pub async fn ai_session_probe(
    state: State<'_, AppState>,
    session_id: String,
) -> Result<Option<AiSessionInfo>, String> {
    let cmd = format!("sh -c '{}'", PROBE);
    let res = ssh::run_exec(&state, &session_id, &cmd, 256 * 1024, 5000).await?;
    Ok(parse(&res.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_latest_interactive_session() {
        let out = concat!(
            r#"{"pid":1,"sessionId":"a","cwd":"/x","kind":"interactive","updatedAt":5}"#, "\n",
            r#"{"pid":2,"sessionId":"b","cwd":"/y","kind":"interactive","updatedAt":9,"name":"n"}"#, "\n",
            r#"{"pid":3,"sessionId":"c","cwd":"/z","kind":"sdk","updatedAt":99}"#, "\n",
            "garbage\n",
        );
        let s = parse(out).unwrap();
        assert_eq!(s.session_id, "b");
        assert_eq!(s.cwd, "/y");
        assert_eq!(s.name.as_deref(), Some("n"));
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn keeps_flags_drops_session_and_prompt() {
        assert_eq!(
            resume_args(&v(&["claude", "--dangerously-skip-permissions", "-c"])),
            v(&["--dangerously-skip-permissions"])
        );
        assert_eq!(
            resume_args(&v(&["claude", "--resume", "abc", "--model", "opus", "fix the bug"])),
            v(&["--model", "opus"])
        );
        assert_eq!(
            resume_args(&v(&["claude", "--dangerously-skip-permissions", "fix it", "--session-id=x"])),
            v(&["--dangerously-skip-permissions"])
        );
        assert_eq!(
            resume_args(&v(&["/x/claude", "--permission-mode=plan", "-r", "--verbose", "--", "p"])),
            v(&["--permission-mode=plan", "--verbose"])
        );
        assert!(resume_args(&v(&["claude"])).is_empty());
    }

    #[test]
    fn parse_pairs_argv_lines() {
        let out = concat!(
            r#"{"sessionId":"s","cwd":"/w","kind":"interactive","updatedAt":1}"#, "\n",
            "ARGV claude\u{1f}--dangerously-skip-permissions\u{1f}--resume\u{1f}s\u{1f}\n",
        );
        let s = parse(out).unwrap();
        assert_eq!(s.args, v(&["--dangerously-skip-permissions"]));
    }

    #[test]
    fn none_when_empty() {
        assert!(parse("").is_none());
    }

    #[test]
    fn probe_has_no_single_quotes() {
        assert!(!PROBE.contains('\''));
    }
}
