import { ShieldAlert, ShieldCheck } from "lucide-react";

import { Notice } from "../../components/Notice.tsx";
import { formatSchoolTime } from "./labels.ts";
import type { SpoofAlert } from "./realtimeApi.ts";

/** Earlier alerts listed as badges under the newest one. */
const EARLIER_SHOWN = 6;

export interface SpoofAlertBannerProps {
  /** Newest first. */
  alerts: SpoofAlert[];
  timeZone: string;
}

/**
 * Live spoof alert badge naming the `Kiosk` and time of each
 * `spoof_detected` `Scan Event` today (FR-008). No frame or `Person` is
 * shown because none is stored (NFR-004).
 */
export function SpoofAlertBanner({ alerts, timeZone }: SpoofAlertBannerProps) {
  const [latest, ...earlier] = alerts;

  if (!latest) {
    return (
      <section aria-label="Spoof alerts" className="mb-5">
        <p className="flex items-center gap-2 px-0.5 text-[13px] text-muted">
          <ShieldCheck aria-hidden="true" className="size-4 text-running" strokeWidth={1.75} />
          No spoof attempts today.
        </p>
      </section>
    );
  }

  const shown = earlier.slice(0, EARLIER_SHOWN);
  const hidden = earlier.length - shown.length;

  return (
    <section aria-label="Spoof alerts" className="mb-5">
      <Notice
        tone="stop"
        icon={ShieldAlert}
        role="alert"
        title={`Spoof attempt at ${latest.kiosk_name}, ${formatSchoolTime(latest.occurred_at, timeZone)}`}
      >
        <p className="text-muted">
          {alerts.length === 1
            ? "A Kiosk rejected a face as a possible photo, screen, or mask. Check on that Kiosk."
            : `${alerts.length} spoof attempts today. Check on the Kiosks named here.`}
        </p>
        {shown.length > 0 && (
          <ul aria-label="Earlier spoof alerts" className="flex flex-wrap gap-1.5">
            {shown.map((alert) => (
              <li
                key={alert.scan_event_id}
                className="inline-flex h-[22px] items-center gap-1.5 rounded-md bg-surface px-2 text-xs font-medium"
              >
                <span>{alert.kiosk_name}</span>
                <span className="text-muted tabular-nums">{formatSchoolTime(alert.occurred_at, timeZone)}</span>
              </li>
            ))}
            {hidden > 0 && (
              <li className="inline-flex h-[22px] items-center px-1 text-xs text-muted">and {hidden} more</li>
            )}
          </ul>
        )}
      </Notice>
    </section>
  );
}
