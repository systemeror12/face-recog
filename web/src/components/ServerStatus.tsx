import { useEffect, useState } from "react";

import { fetchHealth, type HealthState } from "../lib/health.ts";
import { StatusDot, type StatusTone } from "./StatusDot.tsx";

const STATUS_COPY: Record<HealthState["kind"], { label: string; tone: StatusTone }> = {
  checking: { label: "Checking server…", tone: "idle" },
  online: { label: "Server online", tone: "running" },
  degraded: { label: "Database unavailable", tone: "pending" },
  unreachable: { label: "Server unreachable", tone: "blocked" },
};

/** One-line server status from the `/health` probe (NFR-007). */
export function ServerStatus() {
  const [health, setHealth] = useState<HealthState>({ kind: "checking" });

  useEffect(() => {
    const controller = new AbortController();
    fetchHealth(controller.signal)
      .then(setHealth)
      .catch(() => {
        // Aborted on unmount; nothing to update.
      });
    return () => controller.abort();
  }, []);

  const status = STATUS_COPY[health.kind];

  return (
    <p role="status" className="flex items-center gap-2 text-[12.5px] text-muted">
      <StatusDot tone={status.tone} />
      <span>{status.label}</span>
      {"version" in health && <span className="ml-auto tabular-nums">v{health.version}</span>}
    </p>
  );
}
