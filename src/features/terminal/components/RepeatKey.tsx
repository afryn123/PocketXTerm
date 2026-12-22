import { useLayoutEffect, useRef, type ReactNode } from "react";

/** Repeat only while the original pointer is held over this key. */
export function RepeatKey({ title, disabled, onPress, children }: {
  title: string;
  disabled: boolean;
  onPress: () => Promise<void> | undefined;
  children: ReactNode;
}) {
  const stop = useRef<() => void>(() => {});
  useLayoutEffect(() => () => stop.current(), [disabled]);

  return (
    <button
      type="button"
      className="terminal-key"
      style={{ touchAction: "none" }}
      aria-label={title}
      title={title}
      disabled={disabled}
      onContextMenu={event => event.preventDefault()}
      onPointerDown={event => {
        event.preventDefault();
        if (disabled || !event.isPrimary || event.button !== 0) return;
        stop.current();
        const button: HTMLButtonElement = event.currentTarget;
        const id = event.pointerId;
        const controller = new AbortController();
        const { signal } = controller;
        let timer = 0;
        const cancel = () => {
          if (signal.aborted) return;
          controller.abort();
          window.clearTimeout(timer);
          if (button.hasPointerCapture(id)) button.releasePointerCapture(id);
          stop.current = () => {};
        };
        stop.current = cancel;
        button.setPointerCapture(id);
        const finish = (e: PointerEvent) => { if (e.pointerId === id) cancel(); };
        button.addEventListener("pointerup", finish, { signal });
        button.addEventListener("pointercancel", finish, { signal });
        button.addEventListener("lostpointercapture", finish, { signal });
        button.addEventListener("pointermove", e => {
          if (e.pointerId !== id) return;
          const r = button.getBoundingClientRect();
          if (e.clientX < r.left || e.clientX >= r.right || e.clientY < r.top || e.clientY >= r.bottom) cancel();
        }, { signal });
        window.addEventListener("blur", cancel, { signal });
        window.addEventListener("pagehide", cancel, { signal });
        document.addEventListener("visibilitychange", cancel, { signal });

        // Retain the modifiers from the initial press for the whole gesture.
        // Wait for each write so a slow backend cannot build a queue of arrows.
        const tick = async (delay: number) => {
          if (signal.aborted || button.disabled || document.hidden) return cancel();
          const started = performance.now();
          const written = onPress();
          if (!written) return cancel();
          try { await written; } catch { return cancel(); }
          if (!signal.aborted) {
            timer = window.setTimeout(() => void tick(60), Math.max(16, delay - (performance.now() - started)));
          }
        };
        void tick(360);
      }}
      onClick={event => {
        // Keyboard and assistive activation have no preceding pointer press.
        if (event.detail === 0) void onPress();
      }}
    >
      {children}
    </button>
  );
}
