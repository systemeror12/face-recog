import type { ReactNode } from "react";

import { KioskClock } from "./KioskClock.tsx";

export interface KioskShellProps {
  kioskName: string;
  /** Mode and lock indicator under the name. */
  status: ReactNode;
  /** Top-right controls: Change mode and Exit Kiosk. */
  headerActions: ReactNode;
  /** Full-bleed background, such as the live camera feed. */
  feed?: ReactNode;
  /** Center stage: the face guide today, the scanning view (`T28`) later. */
  stage: ReactNode;
  /** Bottom Guard toolbar. */
  dock: ReactNode;
  /** One line under the dock. */
  footnote?: ReactNode;
  /** Guard action surface: Undo, `Manual Check-In` (`T29`), Walk-in `Visitor` (`T32`). */
  drawer?: ReactNode;
  /** Blocking overlays: camera recovery, fullscreen lost. */
  overlay?: ReactNode;
}

/**
 * Layout-only frame of the fullscreen `Kiosk` station: slate background,
 * header, stage, Guard dock, and slots. Holds no state and calls no API, so
 * later features plug in through the slots without growing this file.
 */
export function KioskShell({
  kioskName,
  status,
  headerActions,
  feed,
  stage,
  dock,
  footnote,
  drawer,
  overlay,
}: KioskShellProps) {
  return (
    <main className="relative grid min-h-dvh grid-rows-[auto_1fr_auto] overflow-hidden bg-[#0b0e12] text-[#f2f4f7]">
      <div
        aria-hidden="true"
        className="absolute inset-0 bg-[radial-gradient(70%_60%_at_50%_42%,#1e2630_0%,#10151b_55%,#0b0e12_100%)]"
      >
        {feed}
      </div>
      <header className="relative flex flex-wrap items-center gap-3.5 px-4 py-3 sm:px-5 sm:py-4">
        <div className="min-w-0">
          <h1 className="truncate text-[15px] font-semibold">{kioskName}</h1>
          <div className="text-[13px] text-[#aeb4be]">{status}</div>
        </div>
        <KioskClock className="ml-auto" />
        <div className="flex flex-wrap gap-2">{headerActions}</div>
      </header>
      <section aria-label="Scanning" className="relative grid place-items-center px-5 py-3">
        {stage}
      </section>
      <footer className="relative flex flex-col items-center gap-2.5 px-4 pb-6">
        {dock}
        {footnote && <p className="text-[12.5px] text-[#9aa1ad]">{footnote}</p>}
      </footer>
      {drawer}
      {overlay}
    </main>
  );
}
