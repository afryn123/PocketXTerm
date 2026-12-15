import { useLayoutEffect } from "react";

/** Match the visible WebView area instead of a keyboard-obscured page height. */
export function useAppViewport() {
  useLayoutEffect(() => {
    const viewport = window.visualViewport;
    const update = () => {
      const height = Math.min(window.innerHeight, viewport?.height ?? window.innerHeight);
      if (height > 0) document.documentElement.style.setProperty("--app-height", `${Math.round(height)}px`);
    };
    update();
    window.addEventListener("resize", update);
    viewport?.addEventListener("resize", update);
    return () => {
      window.removeEventListener("resize", update);
      viewport?.removeEventListener("resize", update);
      document.documentElement.style.removeProperty("--app-height");
    };
  }, []);
}
