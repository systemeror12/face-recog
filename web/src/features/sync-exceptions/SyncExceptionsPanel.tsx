import { CircleCheck, TriangleAlert, WifiOff } from "lucide-react";
import { useCallback, useEffect, useId, useRef, useState } from "react";

import { EmptyState } from "../../components/EmptyState.tsx";
import { Notice } from "../../components/Notice.tsx";
import { useKiosks } from "../../lib/kiosks.ts";
import { AuditToast } from "../admin-settings/AuditToast.tsx";
import { INPUT_CLASS } from "../admin-settings/inputStyles.ts";
import { LoadError } from "../admin-settings/LoadError.tsx";
import { useAuth } from "../auth/authContext.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import { mayBeUnreachable } from "../offline/index.ts";
import { ExceptionCard } from "./ExceptionCard.tsx";
import { resolvedText, STATUS_LABELS } from "./labels.ts";
import { ResolveExceptionModal } from "./ResolveExceptionModal.tsx";
import {
  type ResolutionAction,
  type Resolved,
  type StatusFilter,
  type SyncException,
  useRefreshSyncExceptions,
  useSyncExceptions,
} from "./syncExceptionsApi.ts";

const FILTERS: ReadonlyArray<{ value: StatusFilter; label: string }> = [
  { value: "pending", label: STATUS_LABELS.pending },
  { value: "resolved", label: STATUS_LABELS.resolved },
  { value: "dismissed", label: STATUS_LABELS.dismissed },
  { value: "all", label: "All" },
];

const EMPTY_TITLES: Record<StatusFilter, string> = {
  pending: "Nothing needs attention",
  resolved: "No resolved entries",
  dismissed: "No dismissed entries",
  all: "No Offline Sync Exceptions",
};

export interface SyncExceptionsPanelProps {
  /** The active `Kiosk` of a `Guard`. Without it the list is campus-wide, for an `Admin`. */
  kioskId?: string;
  /** The secret that unlocked the panel on an `Unattended` `Kiosk` (NFR-002). */
  credential?: ReauthCredential | null;
  /** Changes with each live event about an exception, which loads the list again (FR-008). */
  revision?: number;
  /** The `Kiosk` has no connection. The list stays, but nothing can be resolved. */
  offline?: boolean;
  /** Called when the server may be gone. Must keep its identity between renders. */
  checkConnection?: () => Promise<boolean>;
}

/**
 * **Offline Sync Exceptions** (FR-008, FR-010, NFR-002, NFR-003, NFR-005,
 * FR-3 D4): offline entries that the server could not record, each with the
 * three audited ways to settle it. The `Kiosk` Guard rail and the `Admin`
 * dashboard share this panel.
 */
export function SyncExceptionsPanel({
  kioskId,
  credential = null,
  revision,
  offline = false,
  checkConnection,
}: SyncExceptionsPanelProps) {
  const kioskFilterId = useId();
  const { can } = useAuth();
  const campus = kioskId === undefined;
  const kiosks = useKiosks(campus && can("kiosk.activate"));
  const [status, setStatus] = useState<StatusFilter>("pending");
  const [pickedKiosk, setPickedKiosk] = useState("");
  const { data, error, refetch } = useSyncExceptions(
    { status, kioskId: kioskId ?? (pickedKiosk || undefined) },
    !offline,
  );
  const refresh = useRefreshSyncExceptions();
  const [resolving, setResolving] = useState<{ exception: SyncException; action: ResolutionAction } | null>(null);
  const [settledNotice, setSettledNotice] = useState<string | null>(null);
  const [resolved, setResolved] = useState<Resolved | null>(null);

  const seenRevision = useRef(revision);
  useEffect(() => {
    if (seenRevision.current !== revision) {
      seenRevision.current = revision;
      void refresh();
    }
  }, [refresh, revision]);

  useEffect(() => {
    if (mayBeUnreachable(error)) {
      void checkConnection?.();
    }
  }, [checkConnection, error]);

  const closeModal = useCallback(() => setResolving(null), []);
  const dismissToast = useCallback(() => setResolved(null), []);

  return (
    <div className="grid content-start gap-4">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2.5">
        <div
          role="group"
          aria-label="Status"
          className="inline-flex rounded-lg border border-line-strong bg-surface p-0.5"
        >
          {FILTERS.map(({ value, label }) => (
            <button
              key={value}
              type="button"
              aria-pressed={status === value}
              onClick={() => setStatus(value)}
              className="h-7 cursor-pointer rounded-md px-2.5 text-[12.5px] font-medium text-muted aria-pressed:bg-action aria-pressed:text-white"
            >
              {label}
            </button>
          ))}
        </div>
        {campus && (
          <div className="flex items-center gap-2">
            <label htmlFor={kioskFilterId} className="text-[13px] font-medium">
              Kiosk
            </label>
            <select
              id={kioskFilterId}
              value={pickedKiosk}
              onChange={(event) => setPickedKiosk(event.target.value)}
              className={INPUT_CLASS}
            >
              <option value="">All Kiosks</option>
              {kiosks.data?.map(({ id, name }) => (
                <option key={id} value={id}>
                  {name}
                </option>
              ))}
            </select>
          </div>
        )}
        {data && (
          <p role="status" className="text-[13px] text-muted tabular-nums">
            {data.pending_count === 0 ? "None pending" : `${data.pending_count} pending`}
          </p>
        )}
      </div>

      {offline && (
        <Notice tone="warn" icon={WifiOff} role="status" title="The Kiosk is offline">
          <p>Exceptions load and can be resolved once the connection is back.</p>
        </Notice>
      )}
      {settledNotice && (
        <Notice tone="warn" icon={TriangleAlert} role="alert" title="Already settled">
          <p>{settledNotice}</p>
        </Notice>
      )}

      {!data && !offline && error && (
        <LoadError what="Offline Sync Exceptions" error={error} onRetry={() => void refetch()} />
      )}
      {!data && !offline && !error && <p className="text-muted">Loading Offline Sync Exceptions…</p>}
      {data?.exceptions.length === 0 && (
        <EmptyState icon={CircleCheck} title={EMPTY_TITLES[status]}>
          {status === "pending" && <p>Every offline entry was recorded or settled.</p>}
        </EmptyState>
      )}
      {data && data.exceptions.length > 0 && (
        <ul aria-label="Offline Sync Exceptions" className="grid gap-3">
          {data.exceptions.map((exception) => (
            <ExceptionCard
              key={exception.id}
              exception={exception}
              showKiosk={campus}
              disabled={offline}
              onResolve={(action) => {
                setSettledNotice(null);
                setResolving({ exception, action });
              }}
            />
          ))}
        </ul>
      )}
      {data?.truncated && (
        <p className="text-[13px] text-muted">
          Only the first {data.exceptions.length} are listed. Settle some to see the rest.
        </p>
      )}

      {resolving && (
        <ResolveExceptionModal
          {...resolving}
          credential={credential}
          onResolved={(answer) => {
            setResolving(null);
            setResolved(answer);
            void refresh();
          }}
          onAlreadyResolved={(message) => {
            setResolving(null);
            setSettledNotice(message);
            void refresh();
          }}
          onUnreachable={() => void checkConnection?.()}
          onClose={closeModal}
        />
      )}
      {resolved && (
        <AuditToast key={resolved.audit_log_id} message={resolvedText(resolved)} onDismiss={dismissToast} />
      )}
    </div>
  );
}
