import { act } from "@testing-library/react";
import { vi } from "vitest";

import type { ServerMessage } from "../scanProtocol.ts";

/**
 * A fake browser `WebSocket` for the scan stream. Tests drive the server
 * side: open the socket, send JSON messages, and close it with a code.
 */
export class FakeScanSocket extends EventTarget {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  static instances: FakeScanSocket[] = [];

  readonly url: string;
  binaryType: BinaryType = "blob";
  readyState = FakeScanSocket.CONNECTING;
  /** Frames the client sent, in order. */
  readonly sent: unknown[] = [];
  closedWith: number | null = null;
  onopen: ((event: Event) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;

  constructor(url: string | URL) {
    super();
    this.url = String(url);
    FakeScanSocket.instances.push(this);
  }

  send(data: unknown) {
    if (this.readyState !== FakeScanSocket.OPEN) {
      throw new DOMException("not open", "InvalidStateError");
    }
    this.sent.push(data);
  }

  close(code = 1000) {
    if (this.readyState === FakeScanSocket.CLOSED) {
      return;
    }
    this.closedWith = code;
    this.readyState = FakeScanSocket.CLOSED;
  }

  /** Server side: completes the handshake. */
  serverOpen() {
    this.readyState = FakeScanSocket.OPEN;
    this.onopen?.(new Event("open"));
  }

  /** Server side: one JSON text message. */
  serverSend(message: ServerMessage) {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
  }

  /** Server side: closes the socket with `code`. */
  serverClose(code: number) {
    this.readyState = FakeScanSocket.CLOSED;
    this.onclose?.(new CloseEvent("close", { code }));
  }
}

/** Installs the fake as the global `WebSocket`. `vi.unstubAllGlobals` removes it. */
export function installFakeScanSocket() {
  FakeScanSocket.instances = [];
  vi.stubGlobal("WebSocket", FakeScanSocket);
  return {
    get instances() {
      return FakeScanSocket.instances;
    },
    /** The newest socket. */
    latest(): FakeScanSocket {
      const socket = FakeScanSocket.instances.at(-1);
      if (!socket) {
        throw new Error("No scan socket was opened");
      }
      return socket;
    },
    /** The newest socket once one exists. */
    async opened(): Promise<FakeScanSocket> {
      await vi.waitFor(() => {
        if (FakeScanSocket.instances.length === 0) {
          throw new Error("No scan socket yet");
        }
      });
      return this.latest();
    },
  };
}

/** Runs a server-side action inside `act`, so React flushes the updates. */
export function server(action: () => void) {
  act(action);
}
