import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ManualReceipt } from "../manual-checkin/index.ts";
import {
  checkInVisitor,
  type NewVisitorDetails,
  registerVisitor,
  searchVisitors,
  type VisitDetails,
  type VisitorMatch,
  type VisitorMatches,
} from "./visitorsApi.ts";

/** A checked walk-in, ready to send: a new `Visitor` or a returning one. */
export type VisitorEntry =
  | { kind: "new"; visitor: NewVisitorDetails; visit: VisitDetails }
  | {
      kind: "returning";
      person: VisitorMatch;
      visit: VisitDetails;
      /** The `Guard` saw the duplicate warning and wants to record anyway. */
      confirmDuplicate: boolean;
    };

/** `recorded` is committed and can open an Undo window. `queued` waits for a sync. */
export type VisitorReceipt = ManualReceipt;

/**
 * Where the Walk-in `Visitor` drawer searches and sends entries. The online
 * one calls the backend. The offline one is `createOfflineVisitorSource` in
 * `features/offline`. Both throw an `ApiError`.
 */
export interface VisitorSource {
  /**
   * `null` offline: there is no roster to search (NFR-004). The drawer then
   * opens the new `Visitor` form, and the replay reuses a known `Visitor`.
   */
  search: ((query: string, credential: ReauthCredential | null) => Promise<VisitorMatches>) | null;
  submit(entry: VisitorEntry, credential: ReauthCredential | null): Promise<VisitorReceipt>;
}

export const onlineVisitors: VisitorSource = {
  search: searchVisitors,
  async submit(entry, credential) {
    const confirmation =
      entry.kind === "new"
        ? await registerVisitor({ ...entry.visitor, ...entry.visit }, credential)
        : await checkInVisitor(
            {
              person_id: entry.person.person_id,
              ...entry.visit,
              ...(entry.confirmDuplicate ? { confirm_duplicate: true } : {}),
            },
            credential,
          );
    return { kind: "recorded", confirmation };
  },
};
