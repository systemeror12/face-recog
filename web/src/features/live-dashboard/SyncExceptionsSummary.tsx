import { CircleCheck, TriangleAlert } from "lucide-react";
import { useId, useState } from "react";
import { Link } from "react-router";

import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import { PATHS } from "../../navigation.ts";
import { SyncExceptionsPanel } from "../sync-exceptions/index.ts";

export interface SyncExceptionsSummaryProps {
  /** Live campus-wide count. */
  pending: number;
  revision: number;
}

/**
 * Live count of pending Offline Sync Exceptions on `/live`, with the panel to
 * settle them right there (FR-008, FR-010).
 */
export function SyncExceptionsSummary({ pending, revision }: SyncExceptionsSummaryProps) {
  const panelId = useId();
  const [open, setOpen] = useState(false);
  const controls = (
    <span className="flex flex-wrap items-center gap-3">
      <Button size="sm" aria-expanded={open} aria-controls={panelId} onClick={() => setOpen(!open)}>
        {open ? "Hide" : "Review"}
      </Button>
      <Link to={PATHS.syncExceptions} className="text-[13px] font-medium text-link hover:underline">
        Open full page
      </Link>
    </span>
  );

  return (
    <section aria-label="Offline Sync Exceptions" className="mb-5">
      {pending > 0 ? (
        <Notice
          tone="warn"
          icon={TriangleAlert}
          role="status"
          title={pending === 1 ? "1 Offline Sync Exception pending" : `${pending} Offline Sync Exceptions pending`}
        >
          <p className="text-muted">These offline entries could not be recorded. Correct, match, or dismiss them.</p>
          {controls}
        </Notice>
      ) : (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 px-0.5 text-[13px] text-muted">
          <p role="status" className="flex items-center gap-2">
            <CircleCheck aria-hidden="true" className="size-4 text-running" strokeWidth={1.75} />
            No Offline Sync Exceptions pending.
          </p>
          {controls}
        </div>
      )}
      <div id={panelId} className={open ? "mt-4" : undefined}>
        {open && <SyncExceptionsPanel revision={revision} />}
      </div>
    </section>
  );
}
