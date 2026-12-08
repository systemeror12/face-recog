import { act } from "@testing-library/react";
import { vi } from "vitest";

/**
 * A fake `EventSource` for jsdom, which has none. Tests drive it with
 * `emit` (a named SSE event) and `fail` (a dropped connection).
 */
export class FakeEventSource extends EventTarget {
  static instances: FakeEventSource[] = [];

  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSED = 2;

  readonly url: string;
  readonly withCredentials = false;
  readyState = FakeEventSource.OPEN;

  constructor(url: string | URL) {
    super();
    this.url = String(url);
    FakeEventSource.instances.push(this);
  }

  close() {
    this.readyState = FakeEventSource.CLOSED;
  }

  get closed() {
    return this.readyState === FakeEventSource.CLOSED;
  }

  /** Sends a named SSE event with JSON `data`, wrapped in `act`. */
  emit(type: string, data: unknown, id?: number) {
    act(() => {
      this.dispatchEvent(
        new MessageEvent(type, { data: JSON.stringify(data), lastEventId: id === undefined ? "" : String(id) }),
      );
    });
  }

  /** Simulates a dropped connection. */
  fail() {
    act(() => {
      this.dispatchEvent(new Event("error"));
    });
  }
}

/** Installs the fake and returns a getter for the newest open stream. */
export function installFakeEventSource() {
  FakeEventSource.instances = [];
  vi.stubGlobal("EventSource", FakeEventSource);
  return {
    all: () => FakeEventSource.instances,
    latest: () => {
      const latest = FakeEventSource.instances.at(-1);
      if (!latest) {
        throw new Error("No EventSource was opened");
      }
      return latest;
    },
  };
}
