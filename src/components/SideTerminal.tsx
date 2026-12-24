import { createEffect, createMemo, createSignal, getOwner, onCleanup, onMount, runWithOwner, Show } from "solid-js";
import { C, R } from "../theme";
import { terminalFontFamily, terminalTheme } from "../themes/terminal";
import { applyTerminalSettings } from "./terminalSettings";
import { PanelHeader, panelCard } from "./ui/PanelHeader";
import { Terminal } from "@xterm/xterm";
import { WebglAddon } from "@xterm/addon-webgl";
import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { attachMacImeInput } from "./macImeInput";
import { api } from "../ipc/api";
import { registerOsc52 } from "./osc52";
import { installMiddleClickPaste, isShiftInsert } from "./middlePaste";
import { installWordSelection } from "./wordSelect";
import { isLinux, isMac } from "../stores/connections";
import { installPlainPrimarySelection } from "./copyGuard";
import { general } from "../stores/general";
import {
  closeSideTerm,
  isSideTermOpen,
  setSideTermHeight,
  setSideTermWidth,
  sideTermHeight,
  sideTermSessionId,
  sideTermState,
  sideTermWidth,
} from "../stores/sideTerm";
import { layoutMode, layoutVertical } from "../stores/layout";
import { activeTabId } from "../stores/tabs";

/** `fill`: right-split only — the side terminal is the column's only panel,
 *  so it takes the full height instead of its fixed, draggable height. */
export function SideTerminalPanel(props: { fill?: boolean } = {}) {
  const tabId = () => activeTabId() ?? "";
  const sid = () => sideTermSessionId(tabId());
  const entry = () => sideTermState.entries[tabId()];

  const [dragging, setDragging] = createSignal(false);
  /** True while the xterm helper textarea holds focus. Drives the header's
   *  title tier and its accent dot, so three open panels always say which one
   *  the keyboard is talking to. */
  const [focused, setFocused] = createSignal(false);

  function startDrag(ev: MouseEvent) {
    ev.preventDefault();
    setDragging(true);
    if (layoutVertical() || layoutMode() === "right-split") {
      const startY = ev.clientY;
      const startH = sideTermHeight();
      const onMove = (e: MouseEvent) => setSideTermHeight(startH + (startY - e.clientY));
      const onUp = () => {
        setDragging(false);
        document.removeEventListener("mousemove", onMove);
        document.removeEventListener("mouseup", onUp);
      };
      document.addEventListener("mousemove", onMove);
      document.addEventListener("mouseup", onUp);
    } else {
      const startX = ev.clientX;
      const startW = sideTermWidth();
      const onMove = (e: MouseEvent) => setSideTermWidth(startW + (startX - e.clientX));
      const onUp = () => {
        setDragging(false);
        document.removeEventListener("mousemove", onMove);
        document.removeEventListener("mouseup", onUp);
      };
      document.addEventListener("mousemove", onMove);
      document.addEventListener("mouseup", onUp);
    }
  }

  // right-split: top drag handle only (App.tsx owns column width).
  // SideTerminal takes fixed height at the bottom of the right column, or
  // the whole column when it is the only panel there (nothing to resize against).
  if (layoutMode() === "right-split") {
    return (
      <>
        <Show when={!props.fill}>
          <div
            class="bs-resize"
            data-axis="row"
            data-dragging={dragging() ? "true" : "false"}
            onMouseDown={startDrag}
            style={gapHandle}
            title="Drag to resize"
          />
        </Show>
        <div
          style={{
            ...panelCard(C.bg2),
            ...(props.fill
              ? { flex: "1", "min-height": "0" }
              : { height: `${sideTermHeight()}px`, "flex-shrink": "0" }),
            position: "relative",
          }}
        >
          <SideHeader tabId={tabId()} opening={!!entry()?.opening} error={entry()?.error} focused={focused()} />
          <div style={{ flex: 1, "min-height": 0, position: "relative" }}>
            <Show when={sid()} keyed>
              {(s) => <SideTerminalView sessionId={s} parentTabId={tabId()} onFocusChange={setFocused} />}
            </Show>
          </div>
        </div>
      </>
    );
  }

  return (
    <>
      <div
        class="bs-resize"
        data-axis={layoutVertical() ? "row" : "col"}
        data-dragging={dragging() ? "true" : "false"}
        onMouseDown={startDrag}
        style={layoutVertical() ? rowHandle : colHandle}
        title="Drag to resize"
      />
      <div
        style={layoutVertical() ? {
          height: `${sideTermHeight()}px`,
          width: "100%",
          // The panel header uses chrome colors. The xterm host has its own theme.
          background: C.bg2,
          "border-top": `1px solid ${C.border}`,
          display: "flex",
          "flex-direction": "column",
          "flex-shrink": "0",
          overflow: "hidden",
          color: C.text,
          "font-size": "13px",
          position: "relative",
        } : {
          width: `${sideTermWidth()}px`,
          background: C.bg2,
          "border-left": `1px solid ${C.border}`,
          display: "flex",
          "flex-direction": "column",
          "flex-shrink": "0",
          overflow: "hidden",
          color: C.text,
          "font-size": "13px",
          position: "relative",
        }}
      >
        <SideHeader tabId={tabId()} opening={!!entry()?.opening} error={entry()?.error} focused={focused()} />
        <div style={{ flex: 1, "min-height": 0, position: "relative" }}>
          <Show when={sid()} keyed>
            {(s) => <SideTerminalView sessionId={s} parentTabId={tabId()} onFocusChange={setFocused} />}
          </Show>
        </div>
      </div>
    </>
  );
}

/** One header for both layouts. The status text lives in PanelHeader's meta
 *  slot so the title never shifts when a session is opening or errors. */
function SideHeader(p: { tabId: string; opening: boolean; error?: string; focused: boolean }) {
  return (
    <PanelHeader
      icon="terminal"
      title="Side terminal"
      focused={p.focused}
      meta={
        <Show when={p.error} fallback={p.opening ? "opening…" : undefined}>
          <span style={{ color: C.red }}>{p.error}</span>
        </Show>
      }
      actions={
        <Show when={p.focused}>
          <span style={focusDot} />
        </Show>
      }
      onClose={() => closeSideTerm(p.tabId)}
      closeTitle="Close side terminal"
    />
  );
}

/** 6px accent dot: the panel that owns the keyboard. */
const focusDot = {
  display: "block",
  width: "6px",
  height: "6px",
  "border-radius": R.full,
  background: C.accent,
  "flex-shrink": 0,
} as const;

/** Grab strips. No border of their own: the panel card already draws one, and
 *  a handle hairline next to it is the double line this phase removes. */

/** Right-split: an 8px strip pulled into the 6px gap between two cards with a
 *  -4px margin, so it costs no layout height and the gap stays exactly 6px —
 *  the same trick App.tsx uses for the column handle, rotated. */
const gapHandle = {
  height: "8px",
  margin: "-4px 0",
  cursor: "row-resize",
  "z-index": "5",
} as const;

const rowHandle = {
  height: "4px",
  cursor: "row-resize",
  "z-index": "5",
} as const;

const colHandle = {
  width: "4px",
  cursor: "col-resize",
  "z-index": "5",
} as const;

function SideTerminalView(props: { sessionId: string; parentTabId: string; onFocusChange: (v: boolean) => void }) {
  const theme = createMemo(() => terminalTheme(general()));
  let host!: HTMLDivElement;
  let term: Terminal | undefined;
  let fit: FitAddon | undefined;
  let unlisteners: Array<() => void> = [];

  onMount(async () => {
    // Capture the component owner before any `await`. SolidJS only tracks the
    // owner synchronously, so reactive primitives created after the awaits
    // below (createEffect / onCleanup) would otherwise be owner-less — they'd
    // never be disposed (leaking listeners + an effect on every remount) and
    // log "computations/cleanups created outside a createRoot" warnings.
    const owner = getOwner();
    const settings = general();
    term = new Terminal({
      linkHandler: {
        activate: (_ev, uri) => {
          api.urlOpen(uri).catch((e) => console.warn("url_open failed", e));
        },
      },
      cursorBlink: true,
      fontFamily: terminalFontFamily(settings.terminal_font_family),
      fontSize: settings.side_font_size,
      // Matches Terminal.tsx so the two grids share one optical rhythm.
      lineHeight: 1.2,
      fontWeightBold: 600,
      scrollback: settings.scrollback,
      allowProposedApi: true,
      theme: theme(),
    });
    fit = new FitAddon();
    term.loadAddon(fit);
    // Match modern CLI wcwidth (Unicode 11) so CJK/emoji redraws don't garble.
    // See Terminal.tsx for the full rationale.
    const unicode11 = new Unicode11Addon();
    term.loadAddon(unicode11);
    term.unicode.activeVersion = "11";
    term.loadAddon(
      new WebLinksAddon((_ev, uri) => {
        api.urlOpen(uri).catch((e) => console.warn("url_open failed", e));
      }),
    );
    // OSC 52 clipboard writes from mouse-grabbing TUIs. See osc52.ts.
    registerOsc52(term);
    try {
      term.loadAddon(new WebglAddon());
    } catch {}
    term.open(host);
    fit.fit();
    // CJK-aware double-click selection (full-width punctuation splits words).
    installWordSelection(term);
    // Plain-text X11 PRIMARY instead of WebKit's HTML (see copyGuard.ts).
    installPlainPrimarySelection(term);
    // Shift+Insert: paste via the native clipboard instead of WebKitGTK's
    // own paste (which desyncs the IME and eats the next keystroke). See the
    // matching handler in Terminal.tsx.
    term.attachCustomKeyEventHandler((e) => {
      if (!isLinux() || !isShiftInsert(e)) return true;
      if (e.type === "keydown") {
        e.preventDefault();
        api
          .clipboardReadText()
          .then((text) => {
            if (text) term?.paste(text);
          })
          .catch((err) => console.warn("Shift+Insert paste failed", err));
      }
      return false;
    });
    // Push the actual fitted size to the PTY. side terminals are opened with
    // placeholder cols/rows (100x30), so without this the remote shell sits at
    // a smaller viewport than xterm displays.
    api.sshResize(props.sessionId, term.cols, term.rows).catch(console.error);

    onCleanup(attachMacImeInput(term));

    // WebKitGTK + IME (fcitx5 chewing/pinyin/ibus) workaround: xterm's
    // composition handling on Linux WebKit emits the committed text twice
    // (once via compositionend, once via the trailing input event). Take over
    // IME entirely: write the composed text ourselves on compositionend and
    // swallow the bubble-phase listeners xterm registered on the textarea.
    {
      const ta = term.textarea as HTMLTextAreaElement | null;
      if (ta && !isMac()) {
        const ac = new AbortController();
        let endedAt = 0;
        ta.addEventListener("compositionend", (e) => {
          const ce = e as CompositionEvent;
          const text = ce.data && ce.data.length > 0 ? ce.data : ta.value;
          if (text) {
            api.sshWrite(props.sessionId, text).catch(console.error);
          }
          ta.value = "";
          endedAt = performance.now();
          ce.stopImmediatePropagation();
        }, { capture: true, signal: ac.signal });
        ta.addEventListener("input", (ev) => {
          if (performance.now() - endedAt < 250) {
            ev.stopImmediatePropagation();
            ta.value = "";
          }
        }, { capture: true, signal: ac.signal });
        onCleanup(() => ac.abort());
      }
    }

    // Focus awareness for the header (every platform).
    {
      const ta = term.textarea as HTMLTextAreaElement | null;
      if (ta) {
        const ac = new AbortController();
        ta.addEventListener("focus", () => props.onFocusChange(true), { signal: ac.signal });
        ta.addEventListener("blur", () => props.onFocusChange(false), { signal: ac.signal });
        onCleanup(() => {
          ac.abort();
          props.onFocusChange(false);
        });
      }
    }

    term.onData((data) => {
      api.sshWrite(props.sessionId, data).catch(console.error);
    });
    term.onResize(({ cols, rows }) => {
      api.sshResize(props.sessionId, cols, rows).catch(() => {});
    });

    createEffect(() => {
      if (!term) return;
      const settings = general();
      if (applyTerminalSettings(term, settings, settings.side_font_size, theme())) {
        queueMicrotask(() => {
          if (term && isSideTermOpen(props.parentTabId)) fit?.fit();
        });
      }
    });

    const ulData = await api.onSshData(props.sessionId, (bytes) => term?.write(bytes));
    const ulClose = await api.onSshClose(props.sessionId, (reason) => {
      term?.write(`\r\n\x1b[31m[side terminal closed: ${reason}]\x1b[0m\r\n`);
      // Clear the panel session so the user can reopen.
      // Don't kill again — the channel is gone already.
      closeSideTerm(props.parentTabId, false);
    });
    if (!term) {
      ulData();
      ulClose();
      return;
    }
    unlisteners.push(ulData, ulClose);

    // Auto-copy selection to clipboard on mouseup. Mirrors the main terminal:
    // native arboard (navigator.clipboard can silently fail on WebKitGTK), and
    // ignore non-left buttons so a middle-click paste doesn't re-copy the
    // selection over what was just pasted.
    const onMouseUp = (e: MouseEvent) => {
      if (e.button !== 0) return;
      if (!term?.hasSelection()) return;
      const sel = term.getSelection();
      if (!sel) return;
      api.clipboardWriteText(sel).catch((err) =>
        console.warn("clipboard write failed", err),
      );
    };
    host.addEventListener("mouseup", onMouseUp);

    // Middle-click paste (and the Linux double-paste guard): see middlePaste.ts.
    const removeMiddlePaste = installMiddleClickPaste(host, () => term, () => general().right_click_paste);

    const ro = new ResizeObserver(() => {
      if (isSideTermOpen(props.parentTabId)) fit?.fit();
    });
    ro.observe(host);

    // Re-establish the owner lost across the awaits above for cleanup.
    runWithOwner(owner, () => {
      onCleanup(() => {
        host.removeEventListener("mouseup", onMouseUp);
        removeMiddlePaste();
        ro.disconnect();
      });
    });
    term.focus();
  });

  onCleanup(() => {
    unlisteners.forEach((u) => u());
    term?.dispose();
    term = undefined;
  });

  // Same anatomy as the main terminal host, one notch tighter because the
  // side pane is narrow. Match the canvas color through the host padding.
  return (
    <div
      ref={host}
      // Lets the CommandBar send to this terminal when it holds focus.
      data-side-session={props.sessionId}
      // content-box: FitAddon reads the parent's computed size, which under
      // the global border-box reset would include this padding and over-fit.
      style={{ position: "absolute", inset: "0", padding: "6px 8px 4px 10px", "box-sizing": "content-box", background: theme().background }}
    />
  );
}
