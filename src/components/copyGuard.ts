import { api } from "../ipc/api";
import { isLinux } from "../stores/connections";

/**
 * Keep WebKit's native "copy" from putting the app's own HTML on the
 * clipboard.
 *
 * When focus is not in xterm's helper textarea (e.g. a drag that started in
 * the terminal's padding, or after clicking other chrome), a native copy
 * (Ctrl+Insert, context menu, …) serialises the DOM selection — which can be
 * the entire app, `<div id="root">…` — as text/html plus text/plain. Clipboard
 * bridges such as Barrier forward the HTML flavour and mangle its encoding
 * (UTF-8 bytes read as UTF-16), so Teams/Outlook paste a wall of CJK-looking
 * garbage.
 *
 * This window-level listener runs after xterm's own copy handler (which
 * already writes plain text and calls preventDefault; that text is re-written
 * natively so the clipboard owner is always the same). For every other copy
 * it cancels the native action and writes plain text through the same native
 * clipboard path the rest of the app uses:
 *   1. a selection inside an <input>/<textarea> (settings fields etc.);
 *   2. a DOM selection in a non-terminal panel (git diff, markdown, …);
 *   3. otherwise the active terminal's xterm selection, if any.
 * Nothing is written when there is nothing to copy, so a stray copy never
 * clobbers what the user copied earlier.
 *
 * Linux only: the whole-app HTML comes from WebKitGTK. WebView2 (Windows) and
 * WKWebView (macOS) keep their native copy behaviour untouched.
 */

let terminalSelection: (() => string) | null = null;

/** Register the active terminal's selection getter. Returns an unregister fn. */
export function setActiveTerminalSelection(fn: () => string): () => void {
  terminalSelection = fn;
  return () => {
    if (terminalSelection === fn) terminalSelection = null;
  };
}

function fieldSelection(el: Element | null): string | null {
  if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement)) return null;
  // xterm's helper textarea is handled by xterm itself.
  if (el.classList.contains("xterm-helper-textarea")) return null;
  const { selectionStart, selectionEnd, value } = el;
  if (selectionStart == null || selectionEnd == null || selectionStart === selectionEnd) return null;
  return value.substring(selectionStart, selectionEnd);
}

/** Plain-text DOM selection, but only if it doesn't touch a terminal. A
 *  selection that contains or sits inside an `.xterm` element is the
 *  "whole app got selected" case and is never what the user meant. */
function panelSelection(): string {
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return "";
  const node = sel.getRangeAt(0).commonAncestorContainer;
  const el = node instanceof Element ? node : node.parentElement;
  if (!el || el.closest(".xterm") || el.querySelector(".xterm")) return "";
  return sel.toString();
}

function onCopy(e: ClipboardEvent) {
  if (e.defaultPrevented) {
    // xterm's own copy handler (e.g. the native right-click menu's "Copy")
    // already put plain text on WebKit's clipboard. Re-publish it natively so
    // CLIPBOARD has the same owner and flavours as every other copy path.
    const text = e.clipboardData?.getData("text/plain");
    if (text) api.clipboardWriteText(text).catch((err) => console.warn("clipboard write failed", err));
    return;
  }
  e.preventDefault();
  const text =
    fieldSelection(document.activeElement) ??
    (panelSelection() || terminalSelection?.() || "");
  if (!text) return;
  api.clipboardWriteText(text).catch((err) => console.warn("clipboard write failed", err));
}

export function installCopyGuard(): () => void {
  if (!isLinux()) return () => {};
  window.addEventListener("copy", onCopy);
  return () => window.removeEventListener("copy", onCopy);
}

/**
 * Replace xterm's Linux "select-to-PRIMARY" hook. xterm puts the selection
 * into its helper textarea and calls select(), letting WebKitGTK own the X11
 * PRIMARY selection — but WebKit publishes it with a text/html flavour that
 * wraps the entire app markup (`<div id="root" …>`, ~28 KB). Barrier syncs
 * PRIMARY to other machines and Teams pastes that HTML as garbage. Write the
 * plain text to PRIMARY natively instead. No-op off Linux (the event never
 * fires there). Must be called after `term.open()`.
 */
export function installPlainPrimarySelection(term: import("@xterm/xterm").Terminal): void {
  if (!isLinux()) return;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const emitter = (term as any)._core?._selectionService?._onLinuxMouseSelection;
  if (!emitter || typeof emitter.fire !== "function") {
    console.warn("copyGuard: xterm Linux selection hook not found; PRIMARY may carry HTML");
    return;
  }
  emitter.fire = (text: string) => {
    if (!text) return;
    api.clipboardSetPrimary(text).catch((err) => console.warn("primary selection write failed", err));
  };

  // Right-click goes through the same textarea trick: xterm's contextmenu
  // handler copies the selection into its helper textarea and select()s it so
  // the native menu's "Copy" works, and WebKitGTK grabs PRIMARY with the
  // whole-app HTML again. This listener is added after xterm's on the same
  // element, so it runs right after; once WebKit has claimed PRIMARY, take it
  // back with the plain text.
  term.element?.addEventListener("contextmenu", () => {
    const text = term.getSelection();
    if (!text) return;
    window.setTimeout(() => {
      api.clipboardSetPrimary(text).catch((err) => console.warn("primary selection write failed", err));
    }, PRIMARY_RECLAIM_DELAY_MS);
  });
}

/** Long enough for WebKit to have published its own PRIMARY selection after
 *  the helper textarea's select(), so the native write lands last. */
const PRIMARY_RECLAIM_DELAY_MS = 50;
