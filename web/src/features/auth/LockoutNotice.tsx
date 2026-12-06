import { Lock } from "lucide-react";

import { Notice } from "../../components/Notice.tsx";
import { formatCountdown } from "../../lib/time.ts";

export interface LockoutNoticeProps {
  /** Whole seconds until the server accepts another try. */
  secondsLeft: number;
  /**
   * Heading. Sign-in keeps the default, which never says whether an account
   * exists. Re-authentication of a known `Operator` may say "This account is
   * on hold".
   */
  title?: string;
  className?: string;
}

/**
 * Server-side progressive lockout banner with a live countdown (NFR-001).
 * The countdown is a `timer`, so screen readers announce the banner once
 * instead of every second.
 */
export function LockoutNotice({
  secondsLeft,
  title = "Sign-in is on hold",
  className = "",
}: LockoutNoticeProps) {
  return (
    <Notice tone="stop" icon={Lock} title={title} role="alert" className={className}>
      <p>
        Try again in{" "}
        <b role="timer" className="tabular-nums">
          {formatCountdown(secondsLeft)}
        </b>
        .
      </p>
      <p className="text-muted">
        Five wrong tries in a row. Each hold gets longer: 30 seconds, then 2, 5, and 15 minutes.
        An Admin can lift it sooner.
      </p>
    </Notice>
  );
}
