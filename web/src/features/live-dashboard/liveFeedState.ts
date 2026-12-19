import type {
  AttendanceRecordView,
  Headcount,
  OperationalDayView,
  RealtimeEnvelope,
  RealtimeSnapshot,
  SpoofAlert,
} from "./realtimeApi.ts";

/** Most spoof alerts kept in memory, matching the snapshot limit. */
export const SPOOF_ALERT_LIMIT = 50;

/** What the live dashboard shows, built from a snapshot plus newer events (FR-008). */
export interface LiveFeed {
  /** Highest bus sequence already reflected. Events at or below it are dropped. */
  sequence: number;
  day: OperationalDayView;
  headcount: Headcount;
  /** Today's `Attendance Records`, newest `time_in` first. */
  records: AttendanceRecordView[];
  truncated: boolean;
  /** Newest first. */
  spoofAlerts: SpoofAlert[];
  pendingSyncExceptions: number;
  /**
   * Goes up with each parked or resolved exception, and with each snapshot,
   * since events may have been missed before one. Lists reload on a change.
   */
  syncExceptionsRevision: number;
  /** An event belongs to a later operational day, so the snapshot must reload. */
  dayRolledOver: boolean;
}

export function feedFromSnapshot(snapshot: RealtimeSnapshot): LiveFeed {
  return {
    sequence: snapshot.sequence,
    day: snapshot.operational_day,
    headcount: snapshot.headcount,
    records: snapshot.attendance_records,
    truncated: snapshot.attendance_records_truncated,
    spoofAlerts: snapshot.spoof_alerts,
    pendingSyncExceptions: snapshot.pending_sync_exceptions,
    syncExceptionsRevision: 0,
    dayRolledOver: false,
  };
}

const instant = (iso: string) => Date.parse(iso);

/** Server order: newest `time_in` first, then `id`. */
function compareRecords(a: AttendanceRecordView, b: AttendanceRecordView): number {
  return instant(b.time_in) - instant(a.time_in) || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0);
}

/** Inserts or replaces `record` by `id`, keeping server order. Ignores older copies. */
export function upsertRecord(
  records: AttendanceRecordView[],
  record: AttendanceRecordView,
): AttendanceRecordView[] {
  const existing = records.find((item) => item.id === record.id);
  if (existing && instant(existing.updated_at) > instant(record.updated_at)) {
    return records;
  }
  const rest = existing ? records.filter((item) => item.id !== record.id) : records;
  const at = rest.findIndex((item) => compareRecords(record, item) < 0);
  return at === -1 ? [...rest, record] : [...rest.slice(0, at), record, ...rest.slice(at)];
}

function addSpoofAlert(alerts: SpoofAlert[], alert: SpoofAlert): SpoofAlert[] {
  if (alerts.some((item) => item.scan_event_id === alert.scan_event_id)) {
    return alerts;
  }
  const at = alerts.findIndex((item) => instant(item.occurred_at) < instant(alert.occurred_at));
  const next = at === -1 ? [...alerts, alert] : [...alerts.slice(0, at), alert, ...alerts.slice(at)];
  return next.slice(0, SPOOF_ALERT_LIMIT);
}

/**
 * Applies one live event. Events the feed already reflects (`sequence` at or
 * below the feed's) are dropped, so buffered events and replays are safe.
 * Records from an earlier day (a late correction) only move the headcount.
 */
export function applyEvent(feed: LiveFeed, event: RealtimeEnvelope): LiveFeed {
  if (event.sequence <= feed.sequence) {
    return feed;
  }
  const next = { ...feed, sequence: event.sequence };
  switch (event.type) {
    case "attendance_updated": {
      const { record, headcount } = event.payload;
      next.headcount = headcount;
      if (record.attendance_date > feed.day.date) {
        next.dayRolledOver = true;
      } else if (record.attendance_date === feed.day.date) {
        next.records = upsertRecord(feed.records, record);
      }
      return next;
    }
    case "spoof_alert": {
      const at = instant(event.payload.occurred_at);
      if (at >= instant(feed.day.ends_at)) {
        next.dayRolledOver = true;
      } else if (at >= instant(feed.day.starts_at)) {
        next.spoofAlerts = addSpoofAlert(feed.spoofAlerts, event.payload);
      }
      return next;
    }
    case "sync_exception_parked":
    case "sync_exception_resolved":
      next.pendingSyncExceptions = event.payload.pending_count;
      next.syncExceptionsRevision = feed.syncExceptionsRevision + 1;
      return next;
    default:
      return next;
  }
}

export type FeedAction =
  | { type: "snapshot"; snapshot: RealtimeSnapshot }
  | { type: "event"; event: RealtimeEnvelope };

/** Reducer for `useRealtimeFeed`. A snapshot replaces everything but the revision, which only goes up. */
export function feedReducer(feed: LiveFeed | null, action: FeedAction): LiveFeed | null {
  if (action.type === "snapshot") {
    return {
      ...feedFromSnapshot(action.snapshot),
      syncExceptionsRevision: (feed?.syncExceptionsRevision ?? 0) + 1,
    };
  }
  return feed ? applyEvent(feed, action.event) : feed;
}
