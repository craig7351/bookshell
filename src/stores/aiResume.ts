import { createEffect, createRoot } from "solid-js";
import { api } from "../ipc/api";
import { aiPresent } from "./aiStatus";
import { setTabAiResume, tabConnectionKind, tabs } from "./tabs";

/**
 * Remember which Claude Code session runs in each SSH tab, so a reconnect
 * after a crash / restart can `claude --resume` it (see resumeAiSession in
 * stores/tabs.ts).
 *
 * While a tab's title says an agent is open, the backend probes the tab's own
 * SSH connection (side exec channel, nothing typed) for the Claude process
 * under it and we persist its session id + cwd. The record is dropped when the
 * agent really ends: its title glyph goes away, or a probe finds no Claude on
 * the connection. A disconnect or crash keeps it, which is the whole point.
 */

const FIRST_PROBE_MS = 3_000; // Claude writes its session file right at start
const POLL_MS = 30_000; // picks up /clear and /resume switching sessions

const timers = new Map<string, { sessionId: string; timer: number }>();

async function probe(tabId: string, sessionId: string) {
  let info;
  try {
    info = await api.aiSessionProbe(sessionId);
  } catch (e) {
    console.warn("ai session probe", e);
    return; // unknown, keep whatever we had
  }
  const t = tabs().find((x) => x.id === tabId);
  if (!t || t.sessionId !== sessionId || t.status !== "connected" || !aiPresent(tabId)) return;
  setTabAiResume(tabId, info ? { session_id: info.session_id, cwd: info.cwd, args: info.args } : null);
}

function stop(tabId: string) {
  const entry = timers.get(tabId);
  if (!entry) return;
  window.clearTimeout(entry.timer);
  timers.delete(tabId);
}

function start(tabId: string, sessionId: string) {
  if (timers.get(tabId)?.sessionId === sessionId) return;
  stop(tabId);
  const tick = (delay: number) => {
    const timer = window.setTimeout(async () => {
      await probe(tabId, sessionId);
      if (timers.get(tabId)?.timer === timer) tick(POLL_MS);
    }, delay);
    timers.set(tabId, { sessionId, timer });
  };
  tick(FIRST_PROBE_MS);
}

createRoot(() => {
  createEffect(() => {
    const live = new Set<string>();
    for (const t of tabs()) {
      if (
        aiPresent(t.id) && t.status === "connected" && t.sessionId &&
        tabConnectionKind(t) === "ssh"
      ) {
        live.add(t.id);
        start(t.id, t.sessionId);
      }
    }
    for (const id of [...timers.keys()]) if (!live.has(id)) stop(id);
  });
});

/** The terminal title stopped showing an agent: it exited normally. */
export function aiSessionEnded(tabId: string) {
  setTabAiResume(tabId, null);
}
