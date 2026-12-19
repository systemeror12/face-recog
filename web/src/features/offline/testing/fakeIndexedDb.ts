/**
 * A small in-memory `IDBFactory` with what `offlineQueue.ts` uses: one
 * version, stores with a `keyPath`, and `add`, `getAll`, and `delete`.
 * Values are cloned like in a browser, and a transaction completes after its
 * requests.
 */

type Row = Record<string, unknown>;
interface FakeStore {
  keyPath: string;
  rows: Map<unknown, Row>;
}
type Handler = (() => void) | null;

class FakeRequest {
  result: unknown = undefined;
  error: DOMException | null = null;
  onsuccess: Handler = null;
  onerror: Handler = null;
  onupgradeneeded: Handler = null;
}

class FakeTransaction {
  error: DOMException | null = null;
  oncomplete: Handler = null;
  onerror: Handler = null;
  onabort: Handler = null;
  readonly #store: FakeStore;
  readonly #writable: boolean;
  #waiting = 0;

  constructor(store: FakeStore, writable: boolean) {
    this.#store = store;
    this.#writable = writable;
    this.#request(() => undefined);
  }

  #request(work: () => unknown): FakeRequest {
    const request = new FakeRequest();
    this.#waiting += 1;
    queueMicrotask(() => {
      try {
        request.result = work();
        request.onsuccess?.();
      } catch (error) {
        this.error = error as DOMException;
        request.onerror?.();
        this.onabort?.();
        return;
      }
      this.#waiting -= 1;
      if (this.#waiting === 0) {
        queueMicrotask(() => this.oncomplete?.());
      }
    });
    return request;
  }

  objectStore() {
    const { rows, keyPath } = this.#store;
    const write = (work: () => unknown) => {
      if (!this.#writable) {
        throw new DOMException("The transaction is read-only.", "ReadOnlyError");
      }
      return this.#request(work);
    };
    return {
      add: (value: Row) => {
        const copy = structuredClone(value);
        return write(() => {
          if (rows.has(copy[keyPath])) {
            throw new DOMException("The key exists.", "ConstraintError");
          }
          rows.set(copy[keyPath], copy);
          return copy[keyPath];
        });
      },
      delete: (key: unknown) => write(() => void rows.delete(key)),
      getAll: () => this.#request(() => structuredClone([...rows.values()])),
    };
  }
}

export function createFakeIndexedDb() {
  const databases = new Map<string, Map<string, FakeStore>>();
  const state = { failing: false };

  const factory = {
    open(name: string) {
      const request = new FakeRequest();
      queueMicrotask(() => {
        if (state.failing) {
          request.error = new DOMException("No space left.", "QuotaExceededError");
          request.onerror?.();
          return;
        }
        const existing = databases.get(name);
        const stores = existing ?? new Map<string, FakeStore>();
        databases.set(name, stores);
        request.result = {
          createObjectStore: (store: string, { keyPath }: { keyPath: string }) =>
            void stores.set(store, { keyPath, rows: new Map() }),
          transaction: (store: string, mode: IDBTransactionMode) => {
            const found = stores.get(store);
            if (!found) {
              throw new DOMException("No such store.", "NotFoundError");
            }
            return new FakeTransaction(found, mode === "readwrite");
          },
          close: () => {},
        };
        if (!existing) {
          request.onupgradeneeded?.();
        }
        request.onsuccess?.();
      });
      return request;
    },
  } as unknown as IDBFactory;

  return {
    factory,
    /** Set `failing` to make every open fail, like a full or blocked disk. */
    state,
    /** Every row of every store in every database. */
    rows: (): Row[] =>
      [...databases.values()].flatMap((stores) =>
        [...stores.values()].flatMap((store) => [...store.rows.values()]),
      ),
  };
}
