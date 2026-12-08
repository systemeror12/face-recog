import type { KioskMode } from "../../lib/kiosks.ts";

/**
 * Typed messages of the biometric scan WebSocket (`T24`,
 * `src/kiosks/scan_ws.rs`, FR-004 to FR-007, NFR-003).
 *
 * The browser sends one binary JPEG frame at a time and waits for the reply
 * before the next one. The server answers with JSON tagged by `type`.
 */

/** `GET /api/kiosks/current/scan/ws`, cookie-authenticated on the handshake. */
export const SCAN_WS_PATH = "/api/kiosks/current/scan/ws";

/** Close code after `unavailable`: the face models are not loaded (try again later). */
export const CLOSE_UNAVAILABLE = 1013;
/** Close code after `session_ended`: the `Kiosk` session is gone. */
export const CLOSE_SESSION_ENDED = 4401;
/** Normal close the station sends when it pauses scanning. */
export const CLOSE_NORMAL = 1000;

/** The server's frame size limit, used until `ready` reports its own. */
export const DEFAULT_MAX_FRAME_BYTES = 2 * 1024 * 1024;

/** The guided alignment zone, as fractions of the unmirrored frame. */
export interface AlignmentZone {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export type TrackingStatus =
  | "align_face"
  | "move_closer"
  | "multi_face"
  | "steadying"
  | "locked"
  | "cooldown";

export type ScanOutcome =
  | "checked_in"
  | "checked_out"
  | "cooldown"
  | "no_active_check_in"
  | "spoof_detected"
  | "unknown_face"
  | "inactive_person"
  | "failed";

/** The Guard Undo grant for one recorded scan (FR-006). */
export interface ScanUndoGrant {
  undo_token: string;
  action: "check_in" | "check_out";
  expires_at: string;
}

export interface ScanGuardNotice {
  notice: "missed_checkout_marked" | (string & {});
  message: string;
}

export interface ReadyMessage {
  type: "ready";
  kiosk_id: string;
  mode: KioskMode;
  stability_lock_ms: number;
  zone: AlignmentZone;
  max_frame_bytes: number;
}

export interface TrackingMessage {
  type: "tracking";
  status: TrackingStatus;
  prompt: string | null;
  progress: number;
  faces: number;
}

/**
 * One locked face. Only `checked_in` and `checked_out` carry the
 * confirmation fields. No result ever carries an `LRN`, date of birth,
 * contact information, or `Person` ID (NFR-003).
 */
export interface ResultMessage {
  type: "result";
  outcome: ScanOutcome;
  prompt: string;
  full_name?: string;
  recorded_at?: string;
  attendance_date?: string;
  photo_path?: string | null;
  undo?: ScanUndoGrant | null;
  guard_notice?: ScanGuardNotice | null;
}

export interface FrameRejectedMessage {
  type: "frame_rejected";
  reason: "invalid_image" | "detection_failed" | "unsupported_message";
  prompt: string;
}

export interface UnavailableMessage {
  type: "unavailable";
  prompt: string;
}

export interface SessionEndedMessage {
  type: "session_ended";
  prompt: string;
}

export type ServerMessage =
  | ReadyMessage
  | TrackingMessage
  | ResultMessage
  | FrameRejectedMessage
  | UnavailableMessage
  | SessionEndedMessage;

const TYPES = new Set<ServerMessage["type"]>([
  "ready",
  "tracking",
  "result",
  "frame_rejected",
  "unavailable",
  "session_ended",
]);

/** Parses one text message, or returns `null` for anything unexpected. */
export function parseServerMessage(data: unknown): ServerMessage | null {
  if (typeof data !== "string") {
    return null;
  }
  let value: unknown;
  try {
    value = JSON.parse(data);
  } catch {
    return null;
  }
  if (typeof value !== "object" || value === null) {
    return null;
  }
  const type = (value as { type?: unknown }).type;
  return typeof type === "string" && TYPES.has(type as ServerMessage["type"])
    ? (value as ServerMessage)
    : null;
}

/** The recorded part of a `result`, as the confirmation card and Undo rail need it. */
export interface ScanConfirmation {
  outcome: "checked_in" | "checked_out";
  full_name: string;
  recorded_at: string;
  photo_path: string | null;
  undo: ScanUndoGrant | null;
  guard_notice: ScanGuardNotice | null;
}

/** The confirmation of a recorded scan, or `null` when nothing was written. */
export function confirmationOf(result: ResultMessage): ScanConfirmation | null {
  if (
    (result.outcome !== "checked_in" && result.outcome !== "checked_out") ||
    typeof result.full_name !== "string" ||
    typeof result.recorded_at !== "string"
  ) {
    return null;
  }
  return {
    outcome: result.outcome,
    full_name: result.full_name,
    recorded_at: result.recorded_at,
    photo_path: result.photo_path ?? null,
    undo: result.undo ?? null,
    guard_notice: result.guard_notice ?? null,
  };
}

/** The scan socket URL on this origin: `wss://` over HTTPS, `ws://` otherwise. */
export function scanSocketUrl(location: Pick<Location, "protocol" | "host"> = window.location): string {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  return `${scheme}//${location.host}${SCAN_WS_PATH}`;
}
