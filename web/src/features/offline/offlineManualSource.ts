import { ApiError, isApiError } from "../../lib/api.ts";
import type { KioskMode } from "../../lib/kiosks.ts";
import { holdsLrn } from "../manual-checkin/lrn.ts";
import type { ManualCheckInSource } from "../manual-checkin/index.ts";
import type { NewQueuedEntry, OfflineIdentifierType } from "./offlineQueue.ts";

/** The server's lookup length limit. */
const MAX_IDENTIFIER_CHARS = 200;

const LRN_REFUSED =
  "An LRN can't be saved offline. Use a student, employee, or pass number, or a QR code.";

const TYPES: readonly OfflineIdentifierType[] = ["STUDENT_NO", "EMPLOYEE_NO", "PASS_NO"];

export interface OfflineIdentifier {
  type: OfflineIdentifierType;
  value: string;
}

function refuse(message: string): ApiError {
  return new ApiError({ status: 0, code: "validation", message });
}

/**
 * Reads a typed QR string such as `PASS_NO:V-014`, or a plain ID of
 * `plainType`. Throws a `validation` `ApiError` for an `LRN`, a name, or
 * anything else that must not be queued. The messages never repeat the text.
 */
export function parseOfflineIdentifier(
  text: string,
  plainType: OfflineIdentifierType,
): OfflineIdentifier {
  const input = text.trim();
  if (input === "") {
    throw refuse("Type an ID or scan a QR code.");
  }
  if ([...input].length > MAX_IDENTIFIER_CHARS) {
    throw refuse("That ID is too long. Type it again.");
  }
  if (/\p{Cc}/u.test(input)) {
    throw refuse("That ID has characters that can't be used. Type it again.");
  }
  const prefixes = input.split(":").slice(0, -1);
  if (holdsLrn(input) || prefixes.some((prefix) => prefix.trim().toUpperCase() === "LRN")) {
    throw refuse(LRN_REFUSED);
  }
  const colon = input.indexOf(":");
  if (colon === -1) {
    // A name is personal data and can't be matched offline (NFR-004).
    if (!/\p{N}/u.test(input)) {
      throw refuse("Names can't be used offline. Type a student, employee, or pass number.");
    }
    return { type: plainType, value: input };
  }
  const prefix = input.slice(0, colon).trim().toUpperCase();
  const type = TYPES.find((known) => known === prefix);
  const value = input.slice(colon + 1).trim();
  if (!type || value === "") {
    throw refuse("That QR code can't be used here. Type a student, employee, or pass number.");
  }
  return { type, value };
}

/** Saves `entry`, or throws an `ApiError` that tells the `Guard` it was not saved. */
export async function saveEntry(
  enqueue: (entry: NewQueuedEntry) => Promise<unknown>,
  entry: NewQueuedEntry,
): Promise<void> {
  try {
    await enqueue(entry);
  } catch {
    throw new ApiError({
      status: 0,
      code: "conflict",
      message: "This browser couldn't save the entry. Write it down and record it later.",
    });
  }
}

export interface OfflineManualSourceOptions {
  kioskId: string;
  /** The `Kiosk` mode, captured with each entry. */
  mode: KioskMode;
  /** What a plain ID without a `<TYPE>:` prefix is. */
  plainType: OfflineIdentifierType;
  /** Saves the entry on this `Kiosk`. `useOfflineSync().enqueue`. */
  enqueue(entry: NewQueuedEntry): Promise<unknown>;
}

/**
 * The `Manual Check-In` source of an offline `Kiosk` (FR-010, NFR-004, FR-3
 * D1, D2). It looks nobody up: it checks the shape of the ID and queues it.
 * Every entry gets an identifier type, because the replay refuses and drops
 * one without it.
 */
export function createOfflineManualSource({
  kioskId,
  mode,
  plainType,
  enqueue,
}: OfflineManualSourceOptions): ManualCheckInSource {
  return {
    searchHint: "Offline: type a student, employee, or pass number, or scan a QR code.",
    async search(query) {
      const { type, value } = parseOfflineIdentifier(query, plainType);
      return { status: "unverified", identifier: `${type}:${value}` };
    },
    async submit({ subject, reason, note }) {
      if (subject.kind !== "raw") {
        throw new Error("An offline Manual Check-In takes a raw identifier only.");
      }
      const { type, value } = parseOfflineIdentifier(subject.identifier, plainType);
      if (note && holdsLrn(note)) {
        throw refuse("Leave the LRN out of the reason.");
      }
      await saveEntry(enqueue, {
        kind: "manual_check_in",
        kiosk_id: kioskId,
        mode,
        identifier_type: type,
        identifier_value: value,
        reason,
        ...(note ? { note } : {}),
      });
      return { kind: "queued", identifier: subject.identifier };
    },
  };
}

/** Whether `error` may mean that the server is down, not that it refused the call. */
export function mayBeUnreachable(error: unknown): boolean {
  return isApiError(error) && (error.code === "network" || error.status >= 500);
}

/**
 * Awaits `call` and checks the connection when it fails. An open drawer pauses
 * the scan socket, so nothing else would notice that the server went away.
 */
export async function watchCall<T>(
  call: Promise<T>,
  checkConnection: () => Promise<boolean>,
): Promise<T> {
  try {
    return await call;
  } catch (error) {
    if (mayBeUnreachable(error)) {
      void checkConnection();
    }
    throw error;
  }
}

/** The online source, which also checks the connection when a call fails. */
export function withConnectionCheck(
  source: ManualCheckInSource,
  checkConnection: () => Promise<boolean>,
): ManualCheckInSource {
  return {
    searchHint: source.searchHint,
    search: (query, credential) => watchCall(source.search(query, credential), checkConnection),
    submit: (entry, credential) => watchCall(source.submit(entry, credential), checkConnection),
  };
}
