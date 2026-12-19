import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import { SyncExceptionsPanel } from "../sync-exceptions/index.ts";
import { FeedNotices } from "./FeedNotices.tsx";
import { FeedStatusBadge } from "./FeedStatusBadge.tsx";
import { useRealtimeFeed } from "./useRealtimeFeed.ts";

const TITLE = "Offline Sync Exceptions";

/**
 * `/sync-exceptions`, guarded by `realtime.view`, which only an `Admin` holds,
 * like the campus-wide list itself (FR-008, FR-010, NFR-002). The live feed
 * tells the panel when to load again.
 */
export function SyncExceptionsPage() {
  const { status, feed, reconnect } = useRealtimeFeed();
  return (
    <PageFrame title={TITLE} actions={<FeedStatusBadge status={status} />}>
      <PageHeader title={TITLE}>
        Entries saved on an offline Kiosk that could not be recorded. New ones appear on their own.
      </PageHeader>
      <FeedNotices status={status} stale={feed !== null} onReconnect={reconnect} />
      <SyncExceptionsPanel revision={feed?.syncExceptionsRevision} />
    </PageFrame>
  );
}
