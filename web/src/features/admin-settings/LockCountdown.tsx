import { Lock } from "lucide-react";
import { useEffect } from "react";

import { formatCountdown } from "../../lib/time.ts";
import { useCountdown } from "../../lib/useCountdown.ts";

export interface LockCountdownProps {
  /** When the lock lifts, in epoch ms. */
  deadline: number;
  /** Called once the countdown reaches zero, to re-read the list. */
  onExpired?: () => void;
}

/** "Locked, 1:50 left" badge that counts down every second (NFR-001). */
export function LockCountdown({ deadline, onExpired }: LockCountdownProps) {
  const remaining = useCountdown(deadline);

  useEffect(() => {
    if (remaining === 0) {
      onExpired?.();
    }
  }, [remaining, onExpired]);

  if (remaining === 0) {
    return (
      <span className="inline-flex h-[22px] items-center rounded-md bg-subtle px-2 text-xs font-medium text-muted">
        Lock ended
      </span>
    );
  }
  return (
    <span className="inline-flex h-[22px] items-center gap-1.5 rounded-md bg-blocked-soft px-2 text-xs font-medium whitespace-nowrap text-blocked tabular-nums">
      <Lock aria-hidden="true" className="size-3" strokeWidth={2} />
      Locked, {formatCountdown(remaining)} left
    </span>
  );
}
