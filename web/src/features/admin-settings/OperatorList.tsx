import type { Permission } from "../auth/index.ts";
import { lockDeadline } from "./lockDeadline.ts";
import { LockCountdown } from "./LockCountdown.tsx";
import { OperatorIdentity } from "./OperatorIdentity.tsx";
import { OperatorPermissionSwitches } from "./OperatorPermissionSwitches.tsx";
import type { OperatorListItem } from "./operatorsApi.ts";
import { SettingsSection } from "./SettingsSection.tsx";

export interface OperatorListProps {
  operators: OperatorListItem[];
  fetchedAt: number;
  onPermissionChange: (operator: OperatorListItem, permission: Permission, granted: boolean) => void;
}

/** Every `Operator` with sign-in state and permission switches. */
export function OperatorList({ operators, fetchedAt, onPermissionChange }: OperatorListProps) {
  return (
    <SettingsSection title="Everyone" description="Role presets set the defaults. Switches adjust one person.">
      {operators.map((operator) => {
        const deadline = lockDeadline(operator, fetchedAt);
        return (
          <div
            key={operator.id}
            aria-label={operator.display_name}
            role="group"
            className="grid gap-x-6 gap-y-3 px-4 py-3.5 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center"
          >
            <OperatorIdentity operator={operator} />
            <div className="flex items-center sm:justify-end">
              {deadline !== null ? (
                <LockCountdown deadline={deadline} />
              ) : (
                <span className="inline-flex h-[22px] items-center rounded-md bg-subtle px-2 text-xs font-medium text-muted">
                  Can sign in
                </span>
              )}
            </div>
            <div className="sm:col-span-2 sm:pl-10">
              <OperatorPermissionSwitches operator={operator} onChange={onPermissionChange} />
            </div>
          </div>
        );
      })}
    </SettingsSection>
  );
}
