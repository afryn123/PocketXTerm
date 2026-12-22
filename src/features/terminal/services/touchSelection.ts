import type { Terminal } from "@xterm/xterm";
import { invoke, isTauri } from "@tauri-apps/api/core";

const HOLD_MS = 450;
const MAX_BYTES = 256 * 1024;
const clamp = (n: number, min: number, max: number) => Math.min(max, Math.max(min, n));
const android = () => isTauri() && /Android/i.test(navigator.userAgent);

const systemClipboard = {
  async write(text: string) {
    if (android()) await invoke("terminal_clipboard", { text });
    else await navigator.clipboard.writeText(text);
  },
  async read() {
    if (!android()) return navigator.clipboard.readText();
    return (await invoke<{ text: string }>("terminal_clipboard", { text: null })).text;
  },
};

type Point = { x: number; y: number };
type Range = { start: number; end: number };

// xterm indexes cells, not UTF-16 characters. A wide glyph occupies two cells.
function glyph(term: Terminal, index: number): Range {
  const line = term.buffer.active.getLine(Math.floor(index / term.cols));
  const x = index % term.cols;
  const width = line?.getCell(x)?.getWidth();
  if (width === 0 && x > 0) return { start: index - 1, end: index + 1 };
  return { start: index, end: index + (width || 1) };
}

function word(term: Terminal, index: number): Range {
  const buffer = term.buffer.active;
  const chars = (i: number) => buffer.getLine(Math.floor(i / term.cols))?.getCell(i % term.cols)?.getChars();
  const range = glyph(term, index);
  const isWord = (i: number) => /[^\s"'()[\]{}<>,;]/u.test(chars(i) ?? "");
  if (!isWord(range.start)) return range;
  const continues = (i: number) => i % term.cols !== 0 || buffer.getLine(i / term.cols)?.isWrapped;
  while (range.start > 0 && continues(range.start)) {
    const prev = glyph(term, range.start - 1);
    if (!isWord(prev.start)) break;
    range.start = prev.start;
  }
  while (range.end < buffer.length * term.cols && continues(range.end) && isWord(range.end)) {
    range.end = glyph(term, range.end).end;
  }
  return range;
}

/** One overlay per visible terminal. No raw terminal output is inserted into HTML. */
export function installTouchSelection(
  term: Terminal,
  connected: () => boolean,
  clipboard = systemClipboard,
  beforePaste?: () => void,
) {
  const root = term.element!;
  const host = root.parentElement!;
  const screen = root.querySelector<HTMLElement>(".xterm-screen")!;
  const listeners = new AbortController();
  const { signal } = listeners;
  const layer = document.createElement("div");
  layer.className = "terminal-selection";
  const menu = document.createElement("div");
  menu.className = "terminal-selection-menu";
  menu.setAttribute("role", "group");
  menu.setAttribute("aria-label", "Terminal selection");
  const status = document.createElement("div");
  status.className = "terminal-selection-status";
  status.setAttribute("role", "status");
  status.hidden = true;
  layer.append(menu, status);
  host.append(layer);
  let active = false;
  let holding = 0;
  let messageTimer = 0;
  let autoScroll = 0;
  let epoch = 0;
  let busy = false;
  let finger: number | null = null;
  let origin: Point = { x: 0, y: 0 };
  let anchor: Range | undefined;
  let pointer: number | undefined;
  let offset: Point = { x: 0, y: 0 };
  let lastPoint: Point | undefined;

  function button(label: string, action: () => void) {
    const el = document.createElement("button");
    el.type = "button";
    el.textContent = label;
    el.addEventListener("click", action, { signal });
    menu.append(el);
    return el;
  }
  function message(text: string) {
    window.clearTimeout(messageTimer);
    status.textContent = text;
    status.hidden = false;
    messageTimer = window.setTimeout(() => { status.hidden = true; }, 2200);
  }
  function release() {
    window.clearTimeout(holding);
    window.clearInterval(autoScroll);
    autoScroll = 0;
    finger = null;
    pointer = undefined;
    anchor = lastPoint = undefined;
  }
  function dismiss() {
    release();
    epoch++;
    active = busy = false;
    menu.hidden = left.hidden = right.hidden = true;
    term.clearSelection();
  }
  function position() {
    if (!active) return;
    const range = term.getSelectionPosition();
    if (!range) { dismiss(); return; }
    const rect = screen.getBoundingClientRect();
    const parent = host.getBoundingClientRect();
    const height = rect.height / term.rows;
    const place = (el: HTMLElement, cell: Point, end: boolean) => {
      const row = cell.y - term.buffer.active.viewportY;
      el.hidden = row < 0 || row >= term.rows;
      const x = rect.left - parent.left + cell.x * rect.width / term.cols;
      const y = rect.top - parent.top + (row + Number(end)) * height;
      el.style.left = clamp(x, 12, parent.width - 12) + "px";
      el.style.top = clamp(y + (end ? 10 : -10), 12, parent.height - 12) + "px";
    };
    place(left, range.start, false);
    place(right, range.end, true);
    const first = (range.start.y - term.buffer.active.viewportY) * height;
    const last = (range.end.y - term.buffer.active.viewportY + 1) * height;
    menu.style.top = clamp(first >= 76 ? first - 72 : last + 28, 4, parent.height - 50) + "px";
    menu.hidden = pointer !== undefined || (finger !== null && !!lastPoint);
    paste.disabled = !connected();
  }

  function indexAt(p: Point) {
    const rect = screen.getBoundingClientRect();
    const x = clamp(Math.floor((p.x - rect.left) * term.cols / rect.width), 0, term.cols - 1);
    const y = clamp(Math.floor((p.y - rect.top) * term.rows / rect.height), 0, term.rows - 1);
    return (term.buffer.active.viewportY + y) * term.cols + x;
  }
  function select(range: Range) {
    const { start, end } = range;
    term.select(start % term.cols, Math.floor(start / term.cols), end - start);
    position();
  }
  function extend(p: Point) {
    if (!anchor) return;
    lastPoint = p;
    const cell = glyph(term, indexAt(p));
    select({ start: Math.min(anchor.start, cell.start), end: Math.max(anchor.end, cell.end) });
    const rect = screen.getBoundingClientRect();
    const direction = p.y < rect.top + 8 ? -1 : p.y > rect.bottom - 8 ? 1 : 0;
    if (!direction || term.buffer.active.type !== "normal") {
      window.clearInterval(autoScroll);
      autoScroll = 0;
    } else if (!autoScroll) {
      autoScroll = window.setInterval(() => {
        if (!lastPoint) return;
        const box = screen.getBoundingClientRect();
        term.scrollLines(lastPoint.y < box.top + 8 ? -1 : 1);
        extend(lastPoint);
      }, 70);
    }
  }

  function handle(end: boolean) {
    const el = document.createElement("div");
    el.className = "terminal-selection-handle " + (end ? "end" : "start");
    el.hidden = true;
    layer.append(el);
    el.addEventListener("pointerdown", e => {
      if (pointer !== undefined || busy) return;
      const r = term.getSelectionPosition();
      if (!r) return;
      e.preventDefault();
      pointer = e.pointerId;
      el.setPointerCapture(e.pointerId);
      const start = r.start.y * term.cols + r.start.x;
      const finish = r.end.y * term.cols + r.end.x - 1;
      anchor = glyph(term, end ? start : finish);
      const moving = end ? finish : start;
      const rect = screen.getBoundingClientRect();
      // Keep the finger offset from the selected cell so it stays visible.
      offset = {
        x: rect.left + (moving % term.cols + .5) * rect.width / term.cols - e.clientX,
        y: rect.top + (Math.floor(moving / term.cols) - term.buffer.active.viewportY + .5) * rect.height / term.rows - e.clientY,
      };
      menu.hidden = true;
    }, { signal });
    el.addEventListener("pointermove", e => {
      if (e.pointerId === pointer) extend({ x: e.clientX + offset.x, y: e.clientY + offset.y });
    }, { signal });
    const finish = (e: PointerEvent) => {
      if (e.pointerId === pointer) { release(); position(); }
    };
    for (const type of ["pointerup", "pointercancel", "lostpointercapture"] as const) {
      el.addEventListener(type, finish, { signal });
    }
    return el;
  }
  const left = handle(false);
  const right = handle(true);

  async function copyText() {
    if (busy || !active) return;
    const text = term.getSelection();
    if (!text) return message("Select text to copy");
    if (new TextEncoder().encode(text).length > MAX_BYTES) return message("Select less text to copy");
    const id = epoch;
    busy = true;
    try {
      await clipboard.write(text);
      if (id === epoch) { dismiss(); message("Copied"); }
    } catch {
      if (id === epoch) message("Could not copy text");
    } finally { if (id === epoch) busy = false; }
  }

  async function pasteText() {
    if (busy || !active || !connected()) return;
    const id = epoch;
    busy = true;
    try {
      const text = await clipboard.read();
      if (id !== epoch || !connected() || document.hidden) return;
      if (!text) return message("Clipboard has no text");
      if (new TextEncoder().encode(text).length > MAX_BYTES) return message("Clipboard text is too large");
      if (/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f-\x9f]/.test(text)) return message("Paste blocked: control characters");
      if (/[\r\n\t]/.test(text) && !window.confirm("This text contains line breaks or tabs and may run commands. Paste into this terminal?")) return;
      if (id === epoch && connected()) {
        dismiss();
        beforePaste?.();
        term.paste(text);
        term.focus();
      }
    } catch {
      if (id === epoch) message("Could not paste text");
    } finally { if (id === epoch) busy = false; }
  }

  menu.hidden = true;
  menu.addEventListener("pointerdown", e => e.preventDefault(), { signal });
  button("Copy", () => void copyText());
  const paste = button("Paste", () => void pasteText());
  button("Select all", () => { term.selectAll(); position(); });
  button("×", dismiss).setAttribute("aria-label", "Clear selection");

  root.addEventListener("touchstart", e => {
    if (active || term.hasSelection()) dismiss();
    else release();
    if (e.touches.length !== 1 || (e.target as Element).closest(".scrollbar")) return;
    const touch = e.touches[0]!;
    finger = touch.identifier;
    origin = { x: touch.clientX, y: touch.clientY };
    holding = window.setTimeout(() => {
      if (finger === null || document.hidden || !screen.clientWidth) return;
      active = true;
      anchor = word(term, indexAt(origin));
      select(anchor);
    }, HOLD_MS);
  }, { signal, passive: true, capture: true });
  root.addEventListener("touchmove", e => {
    if (finger === null) return;
    const t = e.touches[0];
    if (!t || t.identifier !== finger || e.touches.length !== 1) { release(); return; }
    if (!active) {
      if (Math.max(Math.abs(t.clientX - origin.x), Math.abs(t.clientY - origin.y)) >= 6) release();
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (lastPoint || Math.hypot(t.clientX - origin.x, t.clientY - origin.y) >= 6) {
      extend({ x: t.clientX, y: t.clientY });
    }
  }, { signal, passive: false, capture: true });
  root.addEventListener("touchend", e => {
    if (active && finger !== null) e.preventDefault();
    release();
    position();
  }, { signal, passive: false, capture: true });
  root.addEventListener("touchcancel", () => { release(); position(); }, { signal });
  root.addEventListener("contextmenu", e => {
    if (active || finger !== null) { e.preventDefault(); e.stopPropagation(); }
  }, { signal, capture: true });
  root.addEventListener("keydown", e => {
    if (!active) return;
    if (e.key === "Escape") { e.preventDefault(); e.stopPropagation(); }
    dismiss();
  }, { signal, capture: true });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) dismiss();
  }, { signal });
  const subscriptions = [
    term.onSelectionChange(position), term.onScroll(position),
    term.onResize(dismiss), term.buffer.onBufferChange(dismiss),
  ];
  return () => {
    listeners.abort();
    subscriptions.forEach(s => s.dispose());
    dismiss();
    window.clearTimeout(messageTimer);
    layer.remove();
  };
}
