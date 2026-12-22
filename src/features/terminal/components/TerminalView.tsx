import { useEffect, useRef } from "react";
import { getTerminal } from "../services/terminalRegistry";
import { installTouchScroll } from "../services/touchScroll";
import { installTouchSelection } from "../services/touchSelection";
import { getSession } from "@/features/sessions/store";
import { NO_MODIFIERS } from "../keys";

/**
 * Attaches a session's xterm instance to the DOM and keeps it fitted to the
 * available space (soft keyboard, rotation, toolbar changes).
 */
export function TerminalView({ sessionKey, active }: { sessionKey: string; active: boolean }) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const el = ref.current;
    const entry = getTerminal(sessionKey);
    if (!el || !entry) return;
    if (!entry.term.element) {
      entry.term.open(el);
      // Android keyboards otherwise autocorrect and capitalize shell input.
      const ta = entry.term.textarea;
      if (ta) {
        ta.setAttribute("autocorrect", "off");
        ta.setAttribute("autocapitalize", "off");
        ta.setAttribute("autocomplete", "off");
        ta.setAttribute("spellcheck", "false");
        ta.setAttribute("enterkeyhint", "send");
      }
    } else if (entry.term.element.parentElement !== el) {
      el.appendChild(entry.term.element);
    }
    if (!active) return;
    const stopSelection = installTouchSelection(
      entry.term,
      () => getSession(sessionKey)?.state === "connected",
      undefined,
      () => {
        // Pasting a single letter must not turn into a pending Ctrl/Alt shortcut.
        entry.modifiers = NO_MODIFIERS;
        entry.onModifiersConsumed?.();
      },
    );
    const stopScroll = installTouchScroll(entry.term);
    return () => { stopScroll(); stopSelection(); };
  }, [sessionKey, active]);

  useEffect(() => {
    const el = ref.current;
    const entry = getTerminal(sessionKey);
    if (!el || !entry || !active) return;
    let frame = 0;
    let width = 0;
    let height = 0;
    const fit = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        // Fitting a hidden (0×0) element would shrink the remote PTY.
        if (el.clientWidth > 0 && el.clientHeight > 0 && (width !== el.clientWidth || height !== el.clientHeight)) {
          width = el.clientWidth;
          height = el.clientHeight;
          entry.fit.fit();
        }
      });
    };
    const observer = new ResizeObserver(fit);
    observer.observe(el);
    window.visualViewport?.addEventListener("resize", fit);
    fit();
    entry.term.focus();
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      window.visualViewport?.removeEventListener("resize", fit);
    };
  }, [sessionKey, active]);

  return <div ref={ref} className="terminal-output absolute inset-0 overflow-hidden px-1 pt-1" style={{ display: active ? "block" : "none" }} />;
}
