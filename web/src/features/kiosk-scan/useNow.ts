import { useEffect, useState } from "react";

/** The current epoch milliseconds, refreshed every `intervalMs` while `running`. */
export function useNow(running: boolean, intervalMs = 250): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) {
      return;
    }
    const tick = () => setNow(Date.now());
    const timer = window.setInterval(tick, intervalMs);
    // Catch up at once when the rail reappears after a quiet spell.
    const first = window.setTimeout(tick, 0);
    return () => {
      window.clearInterval(timer);
      window.clearTimeout(first);
    };
  }, [running, intervalMs]);
  return now;
}
