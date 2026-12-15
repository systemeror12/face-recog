import { useId, useMemo, useState } from "react";

import type { Kiosk } from "../../lib/kiosks.ts";
import { ManualCheckInDrawer, type ManualCheckInSource } from "../manual-checkin/index.ts";
import { createOfflineManualSource } from "./offlineManualSource.ts";
import type { OfflineIdentifierType } from "./offlineQueue.ts";
import type { OfflineSync } from "./useOfflineSync.ts";

const ID_TYPES: ReadonlyArray<{ value: OfflineIdentifierType; label: string }> = [
  { value: "STUDENT_NO", label: "Student No." },
  { value: "EMPLOYEE_NO", label: "Employee No." },
  { value: "PASS_NO", label: "Pass No." },
];

export interface OfflineManualCheckInProps {
  kiosk: Pick<Kiosk, "id" | "mode">;
  enqueue: OfflineSync["enqueue"];
  /** The entry is saved and its receipt shows until `onClose`. */
  onQueued(): void;
  /** Must keep its identity between renders. */
  onClose(): void;
}

const ignore = () => {};

/**
 * `Manual Check-In` on an offline `Kiosk` (FR-010, NFR-004): the same drawer
 * with the offline source, and a choice of what kind of number a plain ID is.
 * The server can't replay an ID without its type. A QR code brings its own.
 */
export function OfflineManualCheckIn({ kiosk, enqueue, onQueued, onClose }: OfflineManualCheckInProps) {
  const groupName = useId();
  const [plainType, setPlainType] = useState<OfflineIdentifierType>("STUDENT_NO");
  const [step, setStep] = useState<"search" | "confirm" | "queued">("search");
  const [restarts, setRestarts] = useState(0);
  const { id: kioskId, mode } = kiosk;

  const source = useMemo<ManualCheckInSource>(() => {
    const offline = createOfflineManualSource({ kioskId, mode, plainType, enqueue });
    return {
      ...offline,
      async search(query, credential) {
        const found = await offline.search(query, credential);
        setStep("confirm");
        return found;
      },
      async submit(entry, credential) {
        const receipt = await offline.submit(entry, credential);
        setStep("queued");
        onQueued();
        return receipt;
      },
    };
  }, [enqueue, kioskId, mode, onQueued, plainType]);

  function chooseType(next: OfflineIdentifierType) {
    setPlainType(next);
    if (step === "confirm") {
      // The ID on screen was read with the old type, so search again.
      setStep("search");
      setRestarts((count) => count + 1);
    }
  }

  return (
    <>
      {step !== "queued" && (
        <fieldset className="min-w-0 scheme-dark">
          <legend className="mb-2 text-[13px] font-medium">Type of a typed ID</legend>
          <div className="grid grid-cols-3 gap-2">
            {ID_TYPES.map(({ value, label }) => (
              <label
                key={value}
                className="flex h-10 cursor-pointer items-center justify-center rounded border border-white/14 bg-white/6 px-2 text-center text-[13px] font-medium hover:bg-white/12 has-checked:border-[#8dadff] has-checked:bg-[#8dadff]/16 has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-[#8dadff]"
              >
                <input
                  type="radio"
                  name={groupName}
                  value={value}
                  checked={plainType === value}
                  onChange={() => chooseType(value)}
                  className="sr-only"
                />
                {label}
              </label>
            ))}
          </div>
        </fieldset>
      )}
      <ManualCheckInDrawer
        key={restarts}
        mode={mode}
        credential={null}
        source={source}
        // Nothing is recorded or looked up while offline, so neither can happen.
        onRecorded={ignore}
        onRegisterVisitor={ignore}
        onClose={onClose}
      />
    </>
  );
}
