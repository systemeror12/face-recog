import type { KioskMode } from "../../lib/kiosks.ts";
import type { IdentifierType, ManualReasonCode } from "../manual-checkin/manualCheckInApi.ts";
import type { NewVisitorDetails, VisitDetails } from "../visitors/index.ts";

/**
 * The offline `Kiosk` queue in browser `IndexedDB` (FR-010, NFR-004). It
 * holds only entries that wait for a sync, and each one is deleted as soon as
 * the server settles it. The only personal data is what a walk-in `Visitor`
 * just told the `Guard`. Never add the roster, names of known people, `Person`
 * IDs, photos, `LRN`s, consent details, or embeddings here.
 */

const DB_NAME = "facerecog-offline";
const DB_VERSION = 1;
const STORE = "queue";

/** Identifier types the offline queue takes. An `LRN` is never one (FR-3 D1). */
export type OfflineIdentifierType = Exclude<IdentifierType, "LRN">;

interface QueuedBase {
  /** UUID made when the entry is queued. With `kiosk_id` it makes a replay idempotent. */
  client_entry_id: string;
  kiosk_id: string;
  /** The `Kiosk` clock when the `Guard` captured the entry, as ISO UTC. */
  queued_at: string;
  /** The `Kiosk` mode at capture. The replay uses it (FR-3 D3). */
  mode: KioskMode;
}

export interface QueuedManualCheckIn extends QueuedBase {
  kind: "manual_check_in";
  identifier_type: OfflineIdentifierType;
  identifier_value: string;
  reason: ManualReasonCode;
  note?: string;
}

/**
 * A walk-in `Visitor` without biometrics (`QueuedVisitor` in
 * `src/sync_exceptions/mod.rs`, FR-012). The replay checks in an active
 * `Visitor` with the same name and contact number instead of creating another.
 */
export interface QueuedWalkInVisitor extends QueuedBase, NewVisitorDetails, VisitDetails {
  kind: "walk_in_visitor";
}

/** One waiting entry, tagged by `kind` as the replay endpoint reads it. */
export type QueuedEntry = QueuedManualCheckIn | QueuedWalkInVisitor;

type WithoutStamp<Entry> = Entry extends QueuedBase
  ? Omit<Entry, "client_entry_id" | "queued_at">
  : never;

/** An entry before the queue gives it an ID and a time. */
export type NewQueuedEntry = WithoutStamp<QueuedEntry>;

export interface OfflineQueue {
  /** Resolves once the entry is on disk. */
  add(entry: NewQueuedEntry): Promise<QueuedEntry>;
  /** Entries of one `Kiosk`, oldest first. Ties go by `client_entry_id`. */
  list(kioskId: string): Promise<QueuedEntry[]>;
  remove(clientEntryIds: readonly string[]): Promise<void>;
}

function compare(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function openDatabase(factory: IDBFactory): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const request = factory.open(DB_NAME, DB_VERSION);
    request.onupgradeneeded = () => {
      request.result.createObjectStore(STORE, { keyPath: "client_entry_id" });
    };
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error);
  });
}

/**
 * Opens the queue. Tests pass their own `IDBFactory`. Without one, the
 * browser's `indexedDB` is read on every call.
 */
export function createOfflineQueue(factory?: IDBFactory): OfflineQueue {
  /** Runs `work` in one transaction and resolves after it commits. */
  async function run<T>(
    mode: IDBTransactionMode,
    work: (store: IDBObjectStore) => IDBRequest<T> | void,
  ): Promise<T | undefined> {
    const source = factory ?? globalThis.indexedDB;
    if (!source) {
      throw new Error("This browser has no IndexedDB.");
    }
    const db = await openDatabase(source);
    try {
      return await new Promise<T | undefined>((resolve, reject) => {
        // "strict" waits for the disk, so a power cut can't lose a saved entry.
        const transaction = db.transaction(STORE, mode, { durability: "strict" });
        const request = work(transaction.objectStore(STORE));
        transaction.oncomplete = () => resolve(request?.result);
        transaction.onabort = () => reject(transaction.error);
        transaction.onerror = () => reject(transaction.error);
      });
    } finally {
      db.close();
    }
  }

  return {
    async add(entry) {
      const stamped: QueuedEntry = {
        ...entry,
        client_entry_id: crypto.randomUUID(),
        queued_at: new Date().toISOString(),
      };
      await run("readwrite", (store) => store.add(stamped));
      return stamped;
    },
    async list(kioskId) {
      const entries = (await run<QueuedEntry[]>("readonly", (store) => store.getAll())) ?? [];
      return entries
        .filter((entry) => entry.kiosk_id === kioskId)
        .sort(
          (a, b) =>
            compare(a.queued_at, b.queued_at) || compare(a.client_entry_id, b.client_entry_id),
        );
    },
    async remove(clientEntryIds) {
      await run("readwrite", (store) => {
        for (const id of clientEntryIds) {
          store.delete(id);
        }
      });
    },
  };
}

export const offlineQueue = createOfflineQueue();
