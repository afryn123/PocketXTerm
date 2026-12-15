import type { Terminal } from "@xterm/xterm";

/** xterm 6.0 has a virtual wheel viewport but no touch-pan handler (#5489). */
export function installTouchScroll(term: Terminal): () => void {
  const element = term.element;
  const viewport = element?.querySelector<HTMLElement>(".xterm-scrollable-element");
  if (!element || !viewport) return () => {};

  let finger: number | null = null;
  let startX = 0;
  let startY = 0;
  let lastY = 0;
  let lastTime = 0;
  let startedAt = 0;
  let x = 0;
  let y = 0;
  let dragging = false;
  let velocity = 0;
  let pending = 0;
  let partialLine = 0;
  let frame = 0;
  let inertia = 0;

  const stop = () => {
    cancelAnimationFrame(inertia);
    inertia = 0;
    velocity = 0;
  };
  const flush = () => {
    frame = 0;
    if (!pending) return;
    if (term.buffer.active.type === "normal" && term.modes.mouseTrackingMode === "none") {
      // Public buffer scrolling avoids browser-specific legacy wheel signs.
      // Carry sub-row movement so slow drags do not stall between lines.
      const screen = element.querySelector<HTMLElement>(".xterm-screen");
      const lineHeight = (screen?.getBoundingClientRect().height ?? 0) / term.rows;
      if (lineHeight > 0) {
        if (Math.sign(pending) !== Math.sign(partialLine)) partialLine = 0;
        partialLine += pending / lineHeight;
        const lines = Math.trunc(partialLine);
        partialLine -= lines;
        if (lines) term.scrollLines(lines);
      }
      pending = 0;
      return;
    }
    // Use xterm's wheel pipeline for scrollback, alternate-screen arrow keys
    // and mouse-reporting applications. Never scroll the document itself.
    const event = new WheelEvent("wheel", {
      bubbles: true, cancelable: true, deltaMode: WheelEvent.DOM_DELTA_PIXEL,
      deltaY: pending, clientX: x, clientY: y, view: window,
    });
    // Chromium's synthetic legacy wheelDelta fields can use the opposite
    // sign from real wheel events. Force xterm's modern deltaY path.
    Object.defineProperties(event, {
      wheelDeltaY: { value: undefined },
      wheelDeltaX: { value: undefined },
      wheelDelta: { value: undefined },
    });
    viewport.dispatchEvent(event);
    pending = 0;
  };
  const queue = (distance: number) => {
    pending += distance;
    if (!frame) frame = requestAnimationFrame(flush);
  };
  const start = (event: TouchEvent) => {
    stop();
    finger = null;
    dragging = false;
    partialLine = 0;
    if (event.touches.length !== 1 || term.hasSelection()) return;
    if (event.target instanceof Element && event.target.closest(".scrollbar")) return;
    const touch = event.touches[0]!;
    finger = touch.identifier;
    startX = x = touch.clientX;
    startY = lastY = y = touch.clientY;
    startedAt = lastTime = performance.now();
  };
  const move = (event: TouchEvent) => {
    if (finger === null) return;
    if (event.touches.length !== 1) {
      finger = null;
      dragging = false;
      stop();
      return;
    }
    const touch = Array.from(event.touches).find((item) => item.identifier === finger);
    if (!touch) return;
    const now = performance.now();
    if (!dragging) {
      const dx = Math.abs(touch.clientX - startX);
      const dy = Math.abs(touch.clientY - startY);
      if (Math.max(dx, dy) < 6) return;
      // Leave horizontal gestures and long-press text selection alone.
      if (dx > dy || now - startedAt > 450 || term.hasSelection()) {
        finger = null;
        return;
      }
      dragging = true;
    }
    event.preventDefault();
    x = touch.clientX;
    y = touch.clientY;
    const distance = lastY - y;
    const elapsed = Math.max(1, now - lastTime);
    // Reset on reversal so a new drag never inherits momentum in the old direction.
    const sample = distance / elapsed;
    velocity = Math.sign(sample) !== Math.sign(velocity) ? sample : velocity * .25 + sample * .75;
    velocity = Math.max(-3, Math.min(3, velocity));
    queue(distance);
    lastY = y;
    lastTime = now;
  };
  const end = () => {
    finger = null;
    if (!dragging) return;
    dragging = false;
    // Only normal scrollback gets momentum; never keep sending keys/mouse
    // reports to remote interactive programs after the finger has lifted.
    if (term.buffer.active.type !== "normal" || term.modes.mouseTrackingMode !== "none" || performance.now() - lastTime > 80) {
      stop();
      return;
    }
    let previous = performance.now();
    const coast = (now: number) => {
      const elapsed = Math.min(32, now - previous);
      previous = now;
      velocity *= Math.exp(-elapsed / 180);
      if (Math.abs(velocity) < .02 || term.buffer.active.type !== "normal" || term.modes.mouseTrackingMode !== "none") {
        stop();
        return;
      }
      const buffer = term.buffer.active;
      if ((velocity < 0 && buffer.viewportY === 0) || (velocity > 0 && buffer.viewportY === buffer.baseY)) {
        stop();
        return;
      }
      queue(velocity * elapsed);
      inertia = requestAnimationFrame(coast);
    };
    inertia = requestAnimationFrame(coast);
  };
  const cancel = () => {
    finger = null;
    dragging = false;
    stop();
  };
  const wheel = (event: WheelEvent) => { if (event.isTrusted) stop(); };
  element.addEventListener("touchstart", start, { passive: true });
  element.addEventListener("touchmove", move, { passive: false });
  element.addEventListener("touchend", end);
  element.addEventListener("touchcancel", cancel);
  element.addEventListener("wheel", wheel, { passive: true });
  element.addEventListener("keydown", stop);
  return () => {
    cancel();
    cancelAnimationFrame(frame);
    element.removeEventListener("touchstart", start);
    element.removeEventListener("touchmove", move);
    element.removeEventListener("touchend", end);
    element.removeEventListener("touchcancel", cancel);
    element.removeEventListener("wheel", wheel);
    element.removeEventListener("keydown", stop);
  };
}
