import { type ReactNode, useCallback, useEffect, useState } from "react";

import { useAuth } from "../auth/index.ts";
import { KIOSK_GLASS } from "../kiosk/kioskStyles.ts";
import { AlignmentOverlay } from "./AlignmentOverlay.tsx";
import { ConfirmationCard } from "./ConfirmationCard.tsx";
import { confirmationOf, type ResultMessage, type ScanConfirmation } from "./scanProtocol.ts";
import { type ScanConnection, type ScanStreamState, useScanStream } from "./useScanStream.ts";

/** How long a confirmation card stays before scanning shows again. */
export const CONFIRMATION_HOLD_MS = 4_000;
/** How long a prompt-only result (spoof, unknown face, cooldown) stays. */
export const PROMPT_HOLD_MS = 3_000;

type Shown =
  | { kind: "confirmation"; confirmation: ScanConfirmation; at: number }
  | { kind: "prompt"; result: ResultMessage; at: number };

export interface BiometricScanViewProps {
  /** The live camera `<video>`, or `null` while the camera starts or fails. */
  video: HTMLVideoElement | null;
  /** The camera's name when live, for the status chip. */
  cameraLabel: string | null;
  /** Pauses scanning: a dialog, drawer, or blocking overlay covers the stage. */
  paused: boolean;
  /** A recorded scan, for the Undo rail. */
  onRecorded(confirmation: ScanConfirmation, receivedAt: number): void;
  /** Each change of the scan socket, for offline `Kiosk` mode (FR-010). Must keep its identity. */
  onConnectionChange?(connection: ScanConnection): void;
  /** The recent-scan Undo rail beside the guide. */
  rail?: ReactNode;
}

type Tone = "neutral" | "attention";

function headline(stream: ScanStreamState, hasVideo: boolean, paused: boolean): { text: string; tone: Tone } {
  if (!hasVideo) {
    return { text: "Look at the camera", tone: "neutral" };
  }
  if (paused) {
    return { text: "Scanning is paused", tone: "neutral" };
  }
  switch (stream.connection) {
    case "paused":
    case "connecting":
      return { text: "Starting the scanner…", tone: "neutral" };
    case "reconnecting":
      return { text: "Reconnecting to the scanner…", tone: "neutral" };
    case "unavailable":
    case "ended":
      return { text: stream.notice ?? "Scanning is unavailable", tone: "attention" };
    case "live":
      break;
  }
  if (stream.notice) {
    return { text: stream.notice, tone: "attention" };
  }
  const tracking = stream.tracking;
  if (tracking?.status === "multi_face") {
    return { text: tracking.prompt ?? "One person at a time", tone: "attention" };
  }
  if (tracking?.status === "locked") {
    return { text: "Checking…", tone: "neutral" };
  }
  return { text: tracking?.prompt ?? "Look at the camera", tone: "neutral" };
}

/**
 * The biometric scanning stage of the `Kiosk` station (`T28`, FR-004 to
 * FR-007). Streams camera frames to the scan socket, shows the alignment
 * guide with its stability lock progress and the server's prompts, then
 * the privacy-first confirmation card or a non-accusing result prompt.
 */
export function BiometricScanView({
  video,
  cameraLabel,
  paused,
  onRecorded,
  onConnectionChange,
  rail,
}: BiometricScanViewProps) {
  const { refresh } = useAuth();
  const [shown, setShown] = useState<Shown | null>(null);

  const handleResult = useCallback(
    (result: ResultMessage, receivedAt: number) => {
      const confirmation = confirmationOf(result);
      if (confirmation) {
        onRecorded(confirmation, receivedAt);
        setShown({ kind: "confirmation", confirmation, at: receivedAt });
      } else {
        setShown({ kind: "prompt", result, at: receivedAt });
      }
    },
    [onRecorded],
  );

  // The session ended on the server: re-check it, which signs the Kiosk out.
  const handleSessionEnded = useCallback(() => {
    refresh().catch(() => {
      // Unreachable server: keep the screen; the next API call decides.
    });
  }, [refresh]);

  const stream = useScanStream({
    video,
    active: !paused,
    onResult: handleResult,
    onSessionEnded: handleSessionEnded,
  });

  useEffect(() => {
    onConnectionChange?.(stream.connection);
  }, [onConnectionChange, stream.connection]);

  useEffect(() => {
    if (!shown) {
      return;
    }
    const hold = shown.kind === "confirmation" ? CONFIRMATION_HOLD_MS : PROMPT_HOLD_MS;
    const timer = window.setTimeout(() => setShown(null), hold);
    return () => window.clearTimeout(timer);
  }, [shown]);

  const live = stream.connection === "live" && !paused && video !== null;
  const current = live ? shown : null;
  const title =
    current?.kind === "prompt"
      ? { text: current.result.prompt, tone: "attention" as Tone }
      : headline(stream, video !== null, paused);

  return (
    <div className="grid w-full justify-items-center gap-6 lg:block">
      <div className="grid justify-items-center gap-7">
        {current?.kind === "confirmation" ? (
          <ConfirmationCard key={current.at} confirmation={current.confirmation} />
        ) : (
          <AlignmentOverlay
            status={live ? (stream.tracking?.status ?? null) : null}
            progress={live ? (stream.tracking?.progress ?? 0) : 0}
          />
        )}
        <div role="status" aria-live="polite" className="relative min-h-[3lh] text-center">
          {current?.kind === "confirmation" ? (
            <span className="sr-only">
              {current.confirmation.outcome === "checked_in" ? "Checked in" : "Checked out"},{" "}
              {current.confirmation.full_name}
            </span>
          ) : (
            <h2
              className={`max-w-[24ch] text-[clamp(26px,4vw,40px)] leading-tight font-medium tracking-tight ${title.tone === "attention" ? "text-[#f3d49b]" : ""}`}
            >
              {title.text}
            </h2>
          )}
        </div>
        <span
          className={`relative inline-flex h-7 items-center gap-2 rounded-full px-3 text-[12.5px] font-medium text-[#dde1e7] ${KIOSK_GLASS}`}
        >
          <span
            aria-hidden="true"
            className={`size-2 rounded-full ${cameraLabel ? "bg-[#45c495]" : "bg-[#8a919c]"}`}
          />
          {cameraLabel ? `Camera on, ${cameraLabel}` : "Camera starting…"}
        </span>
      </div>
      {rail && <div className="w-full max-w-[340px] lg:absolute lg:top-3 lg:right-5">{rail}</div>}
    </div>
  );
}
