import { CircleAlert, RefreshCw } from "lucide-react";

import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import { LoadError } from "../admin-settings/LoadError.tsx";
import { AttendanceTable } from "./AttendanceTable.tsx";
import { FeedStatusBadge } from "./FeedStatusBadge.tsx";
import { HeadcountCards } from "./HeadcountCards.tsx";
import { formatDayLabel } from "./labels.ts";
import { SpoofAlertBanner } from "./SpoofAlertBanner.tsx";
import { useRealtimeFeed } from "./useRealtimeFeed.ts";

const TITLE = "Live attendance";

/**
 * `/live`, guarded by `realtime.view` (FR-008, NFR-002, NFR-003). Today's
 * `Attendance Records`, present headcount, and spoof alerts, kept current by
 * the server's live feed without a page refresh.
 */
export function LiveDashboardPage() {
  const { status, feed, error, reconnect } = useRealtimeFeed();

  return (
    <PageFrame title={TITLE} actions={<FeedStatusBadge status={status} />}>
      <PageHeader title={TITLE}>
        {feed
          ? `Today's Attendance Records for ${formatDayLabel(feed.day.date)}. New check-ins appear on their own.`
          : "Today's Attendance Records. New check-ins appear on their own."}
      </PageHeader>

      {status === "reconnecting" && feed && (
        <Notice tone="warn" icon={RefreshCw} role="status" className="mb-5" title="Reconnecting to live updates">
          <p className="text-muted">The numbers below may be out of date until the connection returns.</p>
        </Notice>
      )}
      {status === "ended" && (
        <Notice tone="stop" icon={CircleAlert} role="alert" className="mb-5" title="Live updates stopped">
          <p className="text-muted">The server ended live updates for this session. Sign in again if asked.</p>
          <div>
            <Button size="sm" onClick={reconnect}>
              Reconnect
            </Button>
          </div>
        </Notice>
      )}

      {!feed && error !== null && status !== "ended" && (
        <LoadError what="Today's attendance" error={error} onRetry={reconnect} />
      )}
      {!feed && error === null && status !== "ended" && <p className="text-muted">Loading today's attendance…</p>}

      {feed && (
        <>
          <SpoofAlertBanner alerts={feed.spoofAlerts} timeZone={feed.day.school_timezone} />
          <HeadcountCards headcount={feed.headcount} />
          <AttendanceTable
            records={feed.records}
            timeZone={feed.day.school_timezone}
            truncated={feed.truncated}
          />
        </>
      )}
    </PageFrame>
  );
}
