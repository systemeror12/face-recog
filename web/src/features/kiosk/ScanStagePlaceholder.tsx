import { KIOSK_GLASS } from "./kioskStyles.ts";

export interface ScanStagePlaceholderProps {
  /** The camera's name when live, or `null` while it starts or fails. */
  cameraLabel: string | null;
}

/**
 * The station's center stage until the scanning view (`T28`) lands: the
 * teal face guide, the prompt, and the camera state.
 */
export function ScanStagePlaceholder({ cameraLabel }: ScanStagePlaceholderProps) {
  return (
    <div className="grid justify-items-center gap-7">
      <div
        role="img"
        aria-label="Face guide"
        className="aspect-[3/4] w-[min(300px,56vw)] rounded-[32px] border-2 border-[#2bb3bf] shadow-[0_0_0_100vmax_rgb(7_8_10/0.38)]"
      />
      <div className="relative text-center">
        <h2 className="text-[clamp(26px,4vw,40px)] leading-tight font-medium tracking-tight">
          Look at the camera
        </h2>
        <p className="mt-2 text-[15px] text-[#aeb4be]">One person at a time.</p>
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
  );
}
