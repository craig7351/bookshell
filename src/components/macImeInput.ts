import type { Terminal } from "@xterm/xterm";
import { isMac } from "../stores/connections";

/**
 * macOS-only IME fixes; a no-op on Windows and Linux.
 *
 * 1. CapsLock (which switches Zhuyin to English) pressed mid-composition: xterm
 *    takes it as "finish composing now" and sends the text, then the IME's own
 *    compositionend sends it again. Hide that keydown from xterm.
 *
 * 2. macOS WKWebView + IME (e.g. Zhuyin in English mode): a direct character
 *    arrives as beforeinput/input *before* its keydown. While typing fast the
 *    previous key is still held, so xterm (which skips `input` when a keydown is
 *    pending) silently drops the character. Deliver it here instead, and cancel
 *    the default so the textarea and xterm's own handlers never see it.
 */
export function attachMacImeInput(term: Terminal): () => void {
  const ta = term.textarea;
  const root = term.element;
  if (!ta || !root || !isMac()) return () => {};
  // On the parent, in the capture phase, so it runs before xterm's own
  // textarea listener. xterm's custom key handler slot is already taken.
  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "CapsLock" && e.isComposing) e.stopPropagation();
  };
  root.addEventListener("keydown", onKeyDown, true);
  const onBeforeInput = (e: InputEvent) => {
    if (e.inputType !== "insertText" || e.isComposing || !e.data) return;
    e.preventDefault();
    term.input(e.data);
  };
  ta.addEventListener("beforeinput", onBeforeInput);
  return () => {
    root.removeEventListener("keydown", onKeyDown, true);
    ta.removeEventListener("beforeinput", onBeforeInput);
  };
}
