import { useEffect, useState } from "react";

import { fetchHealth, type HealthState } from "./health.ts";

const STATUS_COPY: Record<HealthState["kind"], { label: string; tone: string }> = {
  checking: { label: "Checking server…", tone: "bg-muted" },
  online: { label: "Server online", tone: "bg-running" },
  degraded: { label: "Database unavailable", tone: "bg-pending" },
  unreachable: { label: "Server unreachable", tone: "bg-blocked" },
};

export default function App() {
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
    <main className="min-h-dvh bg-canvas text-ink">
      <div className="mx-auto flex max-w-xl flex-col gap-6 px-4 py-16">
        <header className="flex flex-col gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">FaceRecog</h1>
          <p className="text-muted">Campus Attendance Monitoring</p>
        </header>

        <section
          aria-labelledby="server-status-heading"
          className="rounded-lg border border-line bg-surface p-4"
        >
          <h2 id="server-status-heading" className="text-sm font-medium text-muted">
            Server status
          </h2>
          <p className="mt-2 flex items-center gap-2" role="status">
            <span aria-hidden="true" className={`size-2.5 rounded-full ${status.tone}`} />
            <span>{status.label}</span>
            {"version" in health && (
              <span className="ml-auto text-sm text-muted tabular-nums">v{health.version}</span>
            )}
          </p>
        </section>

        <p className="text-sm text-muted">
          Operator sign-in, Kiosk activation, and settings arrive in upcoming releases.
        </p>
      </div>
    </main>
  );
}
