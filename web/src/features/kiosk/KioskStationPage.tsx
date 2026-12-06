import { ScanFace } from "lucide-react";

/**
 * `/kiosk`, the fullscreen station for a `Kiosk` session. A `Kiosk` session
 * never sees the dashboard shell. Placeholder for the locked station screen.
 */
export function KioskStationPage() {
  return (
    <main className="grid min-h-dvh place-items-center bg-[#0b0e12] px-4 text-[#dde1e7]">
      <div className="grid justify-items-center gap-3 text-center">
        <ScanFace aria-hidden="true" className="size-10 text-[#2bb3bf]" strokeWidth={1.5} />
        <h1 className="text-xl font-medium">This browser is running as a Kiosk</h1>
        <p className="max-w-[48ch] text-sm text-[#9aa1ad]">
          The Kiosk screen arrives in an upcoming release.
        </p>
      </div>
    </main>
  );
}
