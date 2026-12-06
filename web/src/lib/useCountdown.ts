import { useEffect, useState } from "react";

function secondsLeft(deadline: number | null): number {
  if (deadline === null) {
    return 0;
  }
  return Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
}

/**
 * Whole seconds left until `deadline` (epoch milliseconds), updated every
 * second. Returns 0 once the deadline passes or when it is `null`.
 */
export function useCountdown(deadline: number | null): number {
  const [tracked, setTracked] = useState(() => ({ deadline, remaining: secondsLeft(deadline) }));

  // A new deadline resets the count during render, before the first tick.
  let current = tracked;
  if (tracked.deadline !== deadline) {
    current = { deadline, remaining: secondsLeft(deadline) };
    setTracked(current);
  }

  useEffect(() => {
    if (deadline === null) {
      return;
    }
    const timer = window.setInterval(() => {
      const remaining = secondsLeft(deadline);
      setTracked({ deadline, remaining });
      if (remaining === 0) {
        window.clearInterval(timer);
      }
    }, 1000);
    return () => window.clearInterval(timer);
  }, [deadline]);

  return current.remaining;
}
