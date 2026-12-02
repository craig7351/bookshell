import { general } from "../stores/general";
import { activeTabId, tabs } from "../stores/tabs";

/**
 * Keeps the WebGL renderer alive on terminals that are not on screen.
 *
 * Disposing a WebglAddon makes xterm fall back to the DOM renderer, which
 * rebuilds the whole viewport synchronously (~75 ms on an Ivy Bridge iGPU),
 * and that used to happen on every tab switch, in the very frame that shows
 * the new tab — the visible hitch on Shift+↑/↓. Now a terminal keeps its
 * renderer when it goes to the back. Only when more than the configured maximum (default 12) tabs hold
 * one is the surplus released, after the switch has painted, choosing the
 * tabs farthest from the active one in tab order: Shift+↑/↓ walks the tab
 * ring, so the neighbours are what must stay warm (plain LRU would evict
 * exactly the tab the next keypress lands on).
 *
 * The cap stays under WebKit/Chromium's 16-contexts-per-page limit, leaving
 * room for the side terminal, so the engine never has to evict a context
 * itself (which surfaces as a context-loss event).
 */
const DEFAULT_MAX_LIVE = 12;
/** Configurable in Settings > General; clamped so a hand-edited value cannot
 *  reach the browser's own context limit. */
const maxLive = () => Math.max(1, Math.min(14, general().webgl_max_live ?? DEFAULT_MAX_LIVE));
const EVICT_DELAY_MS = 400;

/** Tab id → drops that tab's WebGL renderer. */
const live = new Map<string, () => void>();
let evictTimer: number | undefined;

/** Register `tabId` as holding a live WebGL renderer. */
export function touchWebgl(tabId: string, release: () => void): void {
  live.set(tabId, release);
  if (live.size > maxLive() && evictTimer === undefined) {
    evictTimer = window.setTimeout(evict, EVICT_DELAY_MS);
  }
}

/** Forget `tabId` (terminal disposed or its context already gone). */
export function forgetWebgl(tabId: string): void {
  live.delete(tabId);
}

function evict() {
  evictTimer = undefined;
  if (live.size <= maxLive()) return;
  const order = tabs().map((t) => t.id);
  const n = order.length;
  const at = order.indexOf(activeTabId() ?? "");
  const distance = (id: string) => {
    const i = order.indexOf(id);
    if (i < 0 || at < 0) return Number.MAX_SAFE_INTEGER;
    const d = Math.abs(i - at);
    return Math.min(d, n - d);
  };
  const victims = [...live.keys()]
    .filter((id) => id !== activeTabId())
    .sort((a, b) => distance(b) - distance(a))
    .slice(0, live.size - maxLive());
  for (const id of victims) {
    const release = live.get(id);
    live.delete(id);
    release?.();
  }
}
