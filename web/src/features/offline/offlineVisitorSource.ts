import type { KioskMode } from "../../lib/kiosks.ts";
import type { VisitorSource } from "../visitors/index.ts";
import { saveEntry, watchCall } from "./offlineManualSource.ts";
import type { NewQueuedEntry } from "./offlineQueue.ts";

export interface OfflineVisitorSourceOptions {
  kioskId: string;
  /** The `Kiosk` mode, captured with each entry. A walk-in always checks in. */
  mode: KioskMode;
  /** Saves the entry on this `Kiosk`. `useOfflineSync().enqueue`. */
  enqueue(entry: NewQueuedEntry): Promise<unknown>;
}

/**
 * The Walk-in `Visitor` source of an offline `Kiosk` (FR-010, FR-012,
 * NFR-004). It searches nobody and queues new walk-ins without biometrics.
 * Fields are copied by name, so nothing else in an entry is ever stored.
 */
export function createOfflineVisitorSource({
  kioskId,
  mode,
  enqueue,
}: OfflineVisitorSourceOptions): VisitorSource {
  return {
    search: null,
    async submit(entry) {
      if (entry.kind !== "new") {
        throw new Error("An offline walk-in takes typed Visitor details only.");
      }
      const { visitor, visit } = entry;
      await saveEntry(enqueue, {
        kind: "walk_in_visitor",
        kiosk_id: kioskId,
        mode,
        given_name: visitor.given_name,
        ...(visitor.middle_name ? { middle_name: visitor.middle_name } : {}),
        family_name: visitor.family_name,
        ...(visitor.name_suffix ? { name_suffix: visitor.name_suffix } : {}),
        contact_number: visitor.contact_number,
        is_minor: visitor.is_minor,
        ...(visitor.sex ? { sex: visitor.sex } : {}),
        visit_purpose: visit.visit_purpose,
        visit_host: visit.visit_host,
        pass_no: visit.pass_no,
      });
      return { kind: "queued", identifier: `${visitor.given_name} ${visitor.family_name}` };
    },
  };
}

/** The online source, which also checks the connection when a call fails. */
export function withVisitorConnectionCheck(
  { search, submit }: VisitorSource,
  checkConnection: () => Promise<boolean>,
): VisitorSource {
  return {
    search: search && ((query, credential) => watchCall(search(query, credential), checkConnection)),
    submit: (entry, credential) => watchCall(submit(entry, credential), checkConnection),
  };
}
