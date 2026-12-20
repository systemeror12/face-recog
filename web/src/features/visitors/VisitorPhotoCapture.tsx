import { Camera, RotateCcw, Trash2 } from "lucide-react";
import { useState } from "react";

import { CameraPreview } from "../kiosk/CameraPreview.tsx";
import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { captureFrame } from "../kiosk-scan/frameCapture.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { StepHeading } from "./FormControls.tsx";
import { type CapturedPhoto, MAX_PHOTO_BYTES, MAX_PHOTOS } from "./visitorBiometrics.ts";
import type { VisitProblem } from "./visitProblem.ts";

/** What each photo shows. Only the first one is required (FR-4 D3). */
const SLOTS = [
  { label: "Front-facing", pose: "Look straight at the camera." },
  { label: "Angle 2, optional", pose: "Optional: turn the face a little to the left." },
  { label: "Angle 3, optional", pose: "Optional: turn the face a little to the right." },
] as const;

export interface VisitorPhotoCaptureProps {
  /** The stream the `Kiosk` already has open. `null` while its camera starts or fails. */
  stream: MediaStream | null;
  /** Held by the drawer in memory only (NFR-004). */
  photos: CapturedPhoto[];
  /** A new photo, or a retake of the photo with the ID `replaces`. */
  onCapture(dataUrl: string, replaces: string | null): void;
  onRemove(id: string): void;
  /** Why the last entry was not saved. */
  problem: VisitProblem | null;
  busy: boolean;
  onSubmit(): void;
  /** Check in without biometrics. The photos are dropped. */
  onDecline(): void;
  onBack(): void;
}

function toDataUrl(jpeg: ArrayBuffer): string {
  let binary = "";
  for (const byte of new Uint8Array(jpeg)) {
    binary += String.fromCharCode(byte);
  }
  return `data:image/jpeg;base64,${btoa(binary)}`;
}

/**
 * Takes 1 to 3 photos from the `Kiosk` camera behind the same teal guide as
 * the scanning stage (FR-011, FR-4 D3). The server checks their quality when
 * they are sent. A photo it rejects shows why and is the next one to retake.
 */
export function VisitorPhotoCapture({
  stream,
  photos,
  onCapture,
  onRemove,
  problem,
  busy,
  onSubmit,
  onDecline,
  onBack,
}: VisitorPhotoCaptureProps) {
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const [capturing, setCapturing] = useState(false);
  const [missed, setMissed] = useState(false);

  // The photo to replace: the one the Guard chose, else the first rejected one.
  const rejected = photos.filter((photo) => photo.problem !== null);
  const retake = photos.find((photo) => photo.id === chosen) ?? rejected[0] ?? null;
  const slot = retake ? photos.indexOf(retake) : photos.length;
  const full = slot >= MAX_PHOTOS;

  async function capture() {
    if (!video || capturing) {
      return;
    }
    setCapturing(true);
    const jpeg = await captureFrame(video, MAX_PHOTO_BYTES).catch(() => null);
    setCapturing(false);
    setMissed(jpeg === null);
    if (jpeg) {
      setChosen(null);
      onCapture(toDataUrl(jpeg), retake?.id ?? null);
    }
  }

  const locked = busy || capturing;
  return (
    <div className="grid gap-4">
      <StepHeading>Photos for face recognition</StepHeading>

      {/* The whole frame shows, so nobody outside this picture is in the photo. */}
      <div className="relative grid min-h-[180px] place-items-center overflow-hidden rounded border border-white/12 bg-[#0b0e12]">
        {stream ? (
          <>
            <CameraPreview
              stream={stream}
              label="Photo preview"
              className="block w-full"
              onVideoElement={setVideo}
            />
            <div className="pointer-events-none absolute inset-0 grid place-items-center">
              {/* The look of `AlignmentOverlay`, without its stability lock progress. */}
              <div
                role="img"
                aria-label="Face guide"
                className={`aspect-[3/4] h-[84%] rounded-[24px] border-2 shadow-[0_0_0_100vmax_rgb(7_8_10/0.38)] ${retake?.problem ? "border-[#e0a43a]" : "border-[#2bb3bf]"}`}
              />
            </div>
          </>
        ) : (
          <p role="status" className="text-sm text-[#aeb4be]">
            Camera starting…
          </p>
        )}
      </div>
      <p className="text-[13.5px] text-[#dde1e7]">
        {full
          ? "All 3 photos are taken."
          : `${SLOTS[slot]?.pose} Keep the face inside the guide, with nobody else in view.`}
      </p>
      <button
        type="button"
        disabled={locked || full || !video}
        className={`${KIOSK_BUTTON} justify-center`}
        onClick={() => void capture()}
      >
        <Camera aria-hidden="true" className="size-4" strokeWidth={1.75} />
        {retake ? `Retake photo ${slot + 1}` : full ? "Photos taken" : `Take photo ${slot + 1}`}
      </button>
      {missed && (
        <Notice tone="warning" role="alert">
          <p>The camera gave no picture. Try again.</p>
        </Notice>
      )}

      <ol aria-label="Photos" className="grid grid-cols-3 gap-2">
        {SLOTS.map(({ label }, index) => {
          const photo = photos[index];
          const number = index + 1;
          return (
            <li key={label} aria-label={`Photo ${number}`} className="grid min-w-0 content-start gap-1.5">
              {photo ? (
                <img
                  src={photo.dataUrl}
                  alt={photo.problem ? `Photo ${number}, needs a retake` : `Photo ${number}`}
                  className={`aspect-[4/3] w-full -scale-x-100 rounded border object-cover ${photo.problem ? "border-2 border-[#e0685f]" : "border-white/20"}`}
                />
              ) : (
                <div className="grid aspect-[4/3] place-items-center rounded border border-dashed border-white/20 text-sm text-[#9aa1ad]">
                  {number}
                </div>
              )}
              <span className="text-[12.5px] text-[#bfc5ce]">{label}</span>
              {photo && (
                <div className="flex gap-1.5">
                  <button
                    type="button"
                    aria-label={`Choose photo ${number} to retake`}
                    aria-pressed={retake === photo}
                    title="Retake"
                    disabled={locked}
                    className={`${KIOSK_BUTTON} flex-1 justify-center px-0 aria-pressed:border-[#8dadff]`}
                    onClick={() => setChosen(photo.id)}
                  >
                    <RotateCcw aria-hidden="true" className="size-4" strokeWidth={1.75} />
                  </button>
                  {/* The front-facing photo can only be replaced. */}
                  {index > 0 && (
                    <button
                      type="button"
                      aria-label={`Remove photo ${number}`}
                      title="Remove"
                      disabled={locked}
                      className={`${KIOSK_BUTTON} flex-1 justify-center px-0`}
                      onClick={() => onRemove(photo.id)}
                    >
                      <Trash2 aria-hidden="true" className="size-4" strokeWidth={1.75} />
                    </button>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ol>

      {rejected.length > 0 && (
        <Notice tone="blocked" role="alert">
          {rejected.map((photo) => (
            <p key={photo.id}>
              <span className="font-semibold">Photo {photos.indexOf(photo) + 1}:</span>{" "}
              {photo.problem}
            </p>
          ))}
        </Notice>
      )}
      {(problem?.kind === "error" || (problem?.kind === "photos" && rejected.length === 0)) && (
        <Notice tone="blocked" role="alert">
          <p>{problem.message}</p>
        </Notice>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        <button type="button" className={KIOSK_BUTTON} onClick={onBack} disabled={locked}>
          Back
        </button>
        <button type="button" className={KIOSK_BUTTON} onClick={onDecline} disabled={locked}>
          Continue without biometrics
        </button>
        <button
          type="button"
          disabled={locked || photos.length === 0 || rejected.length > 0}
          className={`${KIOSK_BUTTON_PRIMARY} disabled:cursor-not-allowed disabled:opacity-50`}
          onClick={onSubmit}
        >
          {busy ? "Saving…" : "Check in"}
        </button>
      </div>
    </div>
  );
}
