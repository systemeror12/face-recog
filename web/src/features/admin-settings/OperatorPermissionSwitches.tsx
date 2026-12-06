import type { Permission } from "../auth/index.ts";
import type { OperatorListItem } from "./operatorsApi.ts";
import { PERMISSION_LABELS, SWITCHABLE_PERMISSIONS } from "./permissionLabels.ts";
import { Switch } from "./Switch.tsx";

export interface OperatorPermissionSwitchesProps {
  operator: OperatorListItem;
  /** Asks to set `permission` to `granted`. The switch moves once the server agrees. */
  onChange: (operator: OperatorListItem, permission: Permission, granted: boolean) => void;
}

/** Per-`Operator` permission switches over the role preset (NFR-002). */
export function OperatorPermissionSwitches({ operator, onChange }: OperatorPermissionSwitchesProps) {
  if (operator.role_preset === "admin") {
    return <p className="text-[13px] text-muted">Admins hold every permission. Switches don't apply.</p>;
  }
  return (
    <div
      role="group"
      aria-label={`Permissions for ${operator.display_name}`}
      className="flex flex-wrap gap-x-[18px] gap-y-2"
    >
      {SWITCHABLE_PERMISSIONS.map((permission) => (
        <label key={permission} className="inline-flex cursor-pointer items-center gap-2 text-[13px] whitespace-nowrap">
          <Switch
            checked={operator.permissions.includes(permission)}
            onChange={(event) => onChange(operator, permission, event.target.checked)}
          />
          {PERMISSION_LABELS[permission]}
        </label>
      ))}
    </div>
  );
}
