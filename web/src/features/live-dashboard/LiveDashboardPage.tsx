import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import { LoadError } from "../admin-settings/LoadError.tsx";
import { AttendanceTable } from "./AttendanceTable.tsx";
import { FeedNotices } from "./FeedNotices.tsx";
import { FeedStatusBadge } from "./FeedStatusBadge.tsx";
import { HeadcountCards } from "./HeadcountCards.tsx";
import { formatDayLabel } from "./labels.ts";
import { SpoofAlertBanner } from "./SpoofAlertBanner.tsx";
import { SyncExceptionsSummary } from "./SyncExceptionsSummary.tsx";
import { useRealtimeFeed } from "./useRealtimeFeed.ts";

const TITLE = "Live attendance";

/**
 * `/live`, guarded by `realtime.view` (FR-008, NFR-002, NFR-003). Today's
 * `Attendance Records`, present headcount, spoof alerts, and Offline Sync
 * Exceptions (FR-010), kept current by the server's live feed without a page
 * refresh.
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

      <FeedNotices status={status} stale={feed !== null} onReconnect={reconnect} />

      {!feed && error !== null && status !== "ended" && (
        <LoadError what="Today's attendance" error={error} onRetry={reconnect} />
      )}
      {!feed && error === null && status !== "ended" && <p className="text-muted">Loading today's attendance…</p>}

      {feed && (
        <>
          <SpoofAlertBanner alerts={feed.spoofAlerts} timeZone={feed.day.school_timezone} />
          <SyncExceptionsSummary
            pending={feed.pendingSyncExceptions}
            revision={feed.syncExceptionsRevision}
          />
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
