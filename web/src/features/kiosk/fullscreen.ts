import { type RefObject, useCallback, useEffect, useState } from "react";

/** Whether the page is fullscreen now. */
export function isFullscreen(): boolean {
  return Boolean(document.fullscreenElement);
}

/**
 * Asks for browser fullscreen. Resolves `false` when the browser has no
 * Fullscreen API or refuses (for example without a user gesture).
 */
export async function enterFullscreen(): Promise<boolean> {
  const root = document.documentElement;
  if (typeof root.requestFullscreen !== "function") {
    return false;
  }
  try {
    await root.requestFullscreen();
    return true;
  } catch {
    return false;
  }
}

/** Leaves fullscreen when it is on. Never throws. */
export async function leaveFullscreen(): Promise<void> {
  if (!isFullscreen() || typeof document.exitFullscreen !== "function") {
    return;
  }
  try {
    await document.exitFullscreen();
  } catch {
    // Already left, or the browser refused. Nothing else to undo.
  }
}

/**
 * Tracks when fullscreen is lost while the station runs (NFR-002). `lost`
 * turns true on a `fullscreenchange` that leaves fullscreen, unless
 * `ignoreRef` is set (for example during a re-authenticated exit).
 */
export function useFullscreenLost(ignoreRef: RefObject<boolean>) {
  const [lost, setLost] = useState(false);

  useEffect(() => {
    const onChange = () => {
      if (isFullscreen()) {
        setLost(false);
      } else if (!ignoreRef.current) {
        setLost(true);
      }
    };
    document.addEventListener("fullscreenchange", onChange);
    return () => document.removeEventListener("fullscreenchange", onChange);
  }, [ignoreRef]);

  const clear = useCallback(() => setLost(false), []);
  return { lost, clear };
}
