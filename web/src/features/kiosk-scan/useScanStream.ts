import { useEffect, useEffectEvent, useState } from "react";

import { captureFrame } from "./frameCapture.ts";
import {
  type AlignmentZone,
  CLOSE_NORMAL,
  CLOSE_SESSION_ENDED,
  CLOSE_UNAVAILABLE,
  DEFAULT_MAX_FRAME_BYTES,
  parseServerMessage,
  type ResultMessage,
  scanSocketUrl,
  type ServerMessage,
  type TrackingMessage,
} from "./scanProtocol.ts";

/** Shortest gap between a reply and the next frame, so the CPU keeps headroom. */
export const FRAME_GAP_MS = 80;
/** Retry delay while the video has no frame to capture yet. */
export const NO_FRAME_RETRY_MS = 250;
/** First reconnect delay after a dropped socket. It doubles up to the cap. */
export const RECONNECT_BASE_MS = 1_000;
export const RECONNECT_MAX_MS = 15_000;
/** Reconnect delay after `unavailable` (close 1013, face models not loaded). */
export const UNAVAILABLE_RETRY_MS = 30_000;

/**
 * - `paused`: no camera frame, fullscreen lost, or a dialog covers the stage.
 * - `connecting`: the first handshake, before `ready`.
 * - `live`: `ready` arrived and frames are flowing.
 * - `reconnecting`: the socket dropped and a retry is scheduled.
 * - `unavailable`: the server has no face models loaded. Retries slowly.
 * - `ended`: the `Kiosk` session ended. No retry.
 */
export type ScanConnection =
  | "paused"
  | "connecting"
  | "live"
  | "reconnecting"
  | "unavailable"
  | "ended";

export interface ScanStreamState {
  connection: ScanConnection;
  /** The alignment zone from `ready`. */
  zone: AlignmentZone | null;
  /** The latest `tracking` update, or `null` after a reset. */
  tracking: TrackingMessage | null;
  /** A server prompt that replaces tracking: a rejected frame, unavailable, or session ended. */
  notice: string | null;
}

const PAUSED: ScanStreamState = { connection: "paused", zone: null, tracking: null, notice: null };
const CONNECTING: ScanStreamState = { ...PAUSED, connection: "connecting" };

export interface ScanStreamOptions {
  /** The live camera `<video>`, or `null` when the camera is not live. */
  video: HTMLVideoElement | null;
  /** `false` pauses scanning and closes the socket. */
  active: boolean;
  /** Each `result` for a locked face, with the local time it arrived. */
  onResult(result: ResultMessage, receivedAt: number): void;
  /** The server ended the `Kiosk` session (close 4401). */
  onSessionEnded(): void;
}

/**
 * Streams camera frames to the scan WebSocket (`T24`, FR-004). Sends one
 * JPEG frame at a time and only after the server answered the previous one
 * (and after the `result` when a frame locked). Closes the socket while
 * paused, and reconnects with backoff after a transient drop.
 */
export function useScanStream({
  video,
  active,
  onResult,
  onSessionEnded,
}: ScanStreamOptions): ScanStreamState {
  const [state, setState] = useState<ScanStreamState>(CONNECTING);
  const emitResult = useEffectEvent(onResult);
  const emitSessionEnded = useEffectEvent(onSessionEnded);
  const running = active && video !== null;

  useEffect(() => {
    if (!running || !video) {
      return;
    }
    let socket: WebSocket | null = null;
    let stopped = false;
    let ended = false;
    let unavailable = false;
    let attempt = 0;
    let maxFrameBytes = DEFAULT_MAX_FRAME_BYTES;
    let frameTimer: number | undefined;
    let retryTimer: number | undefined;

    const endSession = () => {
      if (ended) {
        return;
      }
      ended = true;
      emitSessionEnded();
    };

    const scheduleFrame = (delay: number) => {
      window.clearTimeout(frameTimer);
      frameTimer = window.setTimeout(() => void sendFrame(), delay);
    };

    const sendFrame = async () => {
      const ws = socket;
      if (stopped || !ws || ws.readyState !== WebSocket.OPEN) {
        return;
      }
      const frame = await captureFrame(video, maxFrameBytes).catch(() => null);
      if (stopped || socket !== ws || ws.readyState !== WebSocket.OPEN) {
        return;
      }
      if (frame) {
        ws.send(frame);
      } else {
        scheduleFrame(NO_FRAME_RETRY_MS);
      }
    };

    const handle = (message: ServerMessage) => {
      switch (message.type) {
        case "ready":
          attempt = 0;
          unavailable = false;
          maxFrameBytes = message.max_frame_bytes || DEFAULT_MAX_FRAME_BYTES;
          setState({ connection: "live", zone: message.zone, tracking: null, notice: null });
          scheduleFrame(0);
          return;
        case "tracking":
          setState((current) => ({ ...current, connection: "live", tracking: message, notice: null }));
          // A locked frame gets a `result` next. Wait for it before the next frame.
          if (message.status !== "locked") {
            scheduleFrame(FRAME_GAP_MS);
          }
          return;
        case "result":
          emitResult(message, Date.now());
          scheduleFrame(FRAME_GAP_MS);
          return;
        case "frame_rejected":
          setState((current) => ({ ...current, tracking: null, notice: message.prompt }));
          scheduleFrame(FRAME_GAP_MS);
          return;
        case "unavailable":
          unavailable = true;
          setState({ ...PAUSED, connection: "unavailable", notice: message.prompt });
          return;
        case "session_ended":
          setState({ ...PAUSED, connection: "ended", notice: message.prompt });
          endSession();
          return;
      }
    };

    const connect = () => {
      const ws = new WebSocket(scanSocketUrl());
      ws.binaryType = "arraybuffer";
      socket = ws;
      ws.onmessage = (event: MessageEvent) => {
        const message = parseServerMessage(event.data);
        if (message && socket === ws && !stopped) {
          handle(message);
        }
      };
      ws.onclose = (event: CloseEvent) => {
        if (socket !== ws || stopped) {
          return;
        }
        socket = null;
        window.clearTimeout(frameTimer);
        if (ended || event.code === CLOSE_SESSION_ENDED) {
          setState((current) => ({ ...PAUSED, connection: "ended", notice: current.notice }));
          endSession();
          return;
        }
        if (unavailable || event.code === CLOSE_UNAVAILABLE) {
          unavailable = true;
          setState((current) => ({ ...PAUSED, connection: "unavailable", notice: current.notice }));
          retryTimer = window.setTimeout(connect, UNAVAILABLE_RETRY_MS);
          return;
        }
        const delay = Math.min(RECONNECT_BASE_MS * 2 ** attempt, RECONNECT_MAX_MS);
        attempt += 1;
        setState({ ...PAUSED, connection: "reconnecting" });
        retryTimer = window.setTimeout(connect, delay);
      };
    };

    connect();

    return () => {
      stopped = true;
      window.clearTimeout(frameTimer);
      window.clearTimeout(retryTimer);
      const ws = socket;
      socket = null;
      if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) {
        ws.close(CLOSE_NORMAL, "scanning paused");
      }
      setState(CONNECTING);
    };
  }, [running, video]);

  return running ? state : PAUSED;
}
