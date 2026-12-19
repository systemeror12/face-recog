import { CircleAlert, RefreshCw } from "lucide-react";

import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import type { FeedStatus } from "./useRealtimeFeed.ts";

export interface FeedNoticesProps {
  status: FeedStatus;
  /** Something loaded earlier is still on screen. */
  stale: boolean;
  onReconnect(): void;
}

/** Says when live updates dropped or stopped, so nobody trusts old numbers (FR-008). */
export function FeedNotices({ status, stale, onReconnect }: FeedNoticesProps) {
  return (
    <>
      {status === "reconnecting" && stale && (
        <Notice tone="warn" icon={RefreshCw} role="status" className="mb-5" title="Reconnecting to live updates">
          <p className="text-muted">The numbers below may be out of date until the connection returns.</p>
        </Notice>
      )}
      {status === "ended" && (
        <Notice tone="stop" icon={CircleAlert} role="alert" className="mb-5" title="Live updates stopped">
          <p className="text-muted">The server ended live updates for this session. Sign in again if asked.</p>
          <div>
            <Button size="sm" onClick={onReconnect}>
              Reconnect
            </Button>
          </div>
        </Notice>
      )}
    </>
  );
}
