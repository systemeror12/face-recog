import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";
import {
  lookupPerson,
  type LookupResult,
  type ManualMatch,
  type ManualReason,
  recordManualCheckIn,
} from "./manualCheckInApi.ts";

/**
 * Who the entry is for: a looked-up `Person`, or a raw identifier that nobody
 * has checked yet. Offline entries are always raw (FR-010, NFR-004).
 */
export type ManualSubject =
  | { kind: "person"; person: ManualMatch }
  | { kind: "raw"; identifier: string };

/** A lookup answer, or a raw identifier accepted without one. */
export type SearchResult = LookupResult | { status: "unverified"; identifier: string };

export interface ManualEntry extends ManualReason {
  subject: ManualSubject;
  /** The `Guard` saw the duplicate warning and wants to record anyway. */
  confirmDuplicate: boolean;
}

/** `recorded` is committed and can open an Undo window. `queued` waits for a sync. */
export type ManualReceipt =
  | { kind: "recorded"; confirmation: ScanConfirmation }
  | { kind: "queued"; identifier: string };

/**
 * Where the drawer looks people up and sends entries. The online one calls
 * the backend. Offline `Kiosk` mode (`T30`, FR-010) passes its own:
 *
 * - `search` validates the text, throws an `ApiError` with code `validation`
 *   for an `LRN`, and resolves `{ status: "unverified", identifier }`.
 * - `submit` stores the raw entry and resolves `{ kind: "queued", identifier }`.
 *
 * Both throw an `ApiError`, whose `validation` and `conflict` messages are
 * shown as they are.
 */
export interface ManualCheckInSource {
  /** Helper text under the search field. */
  searchHint: string;
  search(query: string, credential: ReauthCredential | null): Promise<SearchResult>;
  submit(entry: ManualEntry, credential: ReauthCredential | null): Promise<ManualReceipt>;
}

export const onlineManualCheckIn: ManualCheckInSource = {
  searchHint: "Type an ID or a name, or scan a QR code.",
  search: lookupPerson,
  async submit({ subject, reason, note, confirmDuplicate }, credential) {
    if (subject.kind !== "person") {
      throw new Error("An online Manual Check-In needs a looked-up Person.");
    }
    const confirmation = await recordManualCheckIn(
      {
        person_id: subject.person.person_id,
        reason,
        ...(note ? { note } : {}),
        ...(confirmDuplicate ? { confirm_duplicate: true } : {}),
      },
      credential,
    );
    return { kind: "recorded", confirmation };
  },
};
