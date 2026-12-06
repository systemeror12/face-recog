import { LockOpen } from "lucide-react";

import { Button } from "../../components/Button.tsx";
import { lockDeadline } from "./lockDeadline.ts";
import { LockCountdown } from "./LockCountdown.tsx";
import { OperatorIdentity } from "./OperatorIdentity.tsx";
import type { OperatorListItem } from "./operatorsApi.ts";
import { SettingsSection } from "./SettingsSection.tsx";

export interface LockedOperatorsCardProps {
  /** Every `Operator`. Only those locked right now are listed. */
  operators: OperatorListItem[];
  /** When the list was read, in epoch ms. */
  fetchedAt: number;
  onUnlock: (operator: OperatorListItem) => void;
  onExpired: () => void;
}

/** `Operators` locked out after wrong tries, with a live countdown and Unlock (NFR-001). */
export function LockedOperatorsCard({ operators, fetchedAt, onUnlock, onExpired }: LockedOperatorsCardProps) {
  const locked = operators.filter((operator) => operator.retry_after_secs !== null);
  return (
    <SettingsSection
      title="Locked out"
      description="Five wrong tries lock an Operator out for 30 seconds, then 2, 5, and 15 minutes. Unlocking resets the count."
    >
      {locked.length === 0 ? (
        <p className="px-4 py-3.5 text-[13.5px] text-muted">Nobody is locked out right now.</p>
      ) : (
        locked.map((operator) => {
          const deadline = lockDeadline(operator, fetchedAt);
          return (
            <div
              key={operator.id}
              className="grid gap-x-6 gap-y-2 px-4 py-3.5 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center"
            >
              <OperatorIdentity operator={operator} />
              <div className="flex flex-wrap items-center gap-2.5 sm:justify-end">
                {deadline !== null && <LockCountdown deadline={deadline} onExpired={onExpired} />}
                <Button size="sm" onClick={() => onUnlock(operator)} aria-label={`Unlock ${operator.display_name}`}>
                  <LockOpen aria-hidden="true" className="size-3.5" strokeWidth={2} />
                  Unlock
                </Button>
              </div>
            </div>
          );
        })
      )}
    </SettingsSection>
  );
}
