import { CircleCheck, TriangleAlert } from "lucide-react";
import { useState } from "react";

import { formatClockTime } from "../../lib/time.ts";
import { KIOSK_GLASS } from "../kiosk/kioskStyles.ts";
import type { ScanConfirmation } from "./scanProtocol.ts";

/**
 * Where the enrollment photo is served. `photo_path` is a relative media
 * path. Until a media route serves it, the image fails and the card falls
 * back to initials.
 */
function photoUrl(path: string): string {
  return `/api/media/${path.split("/").filter(Boolean).map(encodeURIComponent).join("/")}`;
}

function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

function EnrollmentPhoto({ path, fullName }: { path: string; fullName: string }) {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <span
        role="img"
        aria-label={fullName}
        className="grid size-20 flex-none place-items-center rounded-full bg-[#2bb3bf]/18 text-2xl font-semibold text-[#8fe3ea]"
      >
        {initials(fullName)}
      </span>
    );
  }
  return (
    <img
      src={photoUrl(path)}
      alt={fullName}
      onError={() => setFailed(true)}
      className="size-20 flex-none rounded-full object-cover"
    />
  );
}

export interface ConfirmationCardProps {
  confirmation: ScanConfirmation;
}

/**
 * The privacy-first confirmation after a recorded scan (FR-006, NFR-003).
 * Shows only the full name, the status and time, any Guard notice, and the
 * enrollment photo when the `Admin` photo toggle sent one. Never an `LRN`,
 * date of birth, or contact information.
 */
export function ConfirmationCard({ confirmation }: ConfirmationCardProps) {
  const { full_name: fullName, outcome, recorded_at: recordedAt, photo_path: photoPath } = confirmation;
  const status = outcome === "checked_in" ? "Checked in" : "Checked out";
  const time = formatClockTime(recordedAt);
  const notice = confirmation.guard_notice;
  return (
    <article
      aria-label="Scan confirmation"
      className={`grid w-[min(420px,88vw)] justify-items-center gap-3 rounded-lg px-6 py-6 text-center ${KIOSK_GLASS}`}
    >
      {photoPath && <EnrollmentPhoto key={photoPath} path={photoPath} fullName={fullName} />}
      <h2 className="text-[clamp(24px,3.6vw,34px)] leading-tight font-semibold tracking-tight">
        {fullName}
      </h2>
      <p className="inline-flex items-center gap-2 text-lg font-medium text-[#7fe0b8]">
        <CircleCheck aria-hidden="true" className="size-5" strokeWidth={2} />
        {status}
        {time && (
          <>
            <span aria-hidden="true" className="text-[#5d646f]">
              ·
            </span>
            <time dateTime={recordedAt} className="text-[#dde1e7] tabular-nums">
              {time}
            </time>
          </>
        )}
      </p>
      {notice && (
        <p
          role="note"
          className="inline-flex items-start gap-2 rounded border border-[#e0a43a]/40 bg-[#e0a43a]/12 px-3 py-2 text-left text-[13.5px] text-[#f3d49b]"
        >
          <TriangleAlert aria-hidden="true" className="mt-0.5 size-4 flex-none" strokeWidth={1.75} />
          {notice.message}
        </p>
      )}
    </article>
  );
}
