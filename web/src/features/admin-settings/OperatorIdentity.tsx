import { ROLE_LABELS } from "../auth/index.ts";
import type { OperatorListItem } from "./operatorsApi.ts";

function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

const BADGE = "inline-flex h-5 items-center rounded-md bg-subtle px-1.5 text-xs font-medium text-muted";

/** Avatar, name, role, and how the `Operator` signs in. */
export function OperatorIdentity({ operator }: { operator: OperatorListItem }) {
  return (
    <div className="flex min-w-0 items-center gap-3">
      <span
        aria-hidden="true"
        className="grid size-7 flex-none place-items-center rounded-full bg-action-soft text-xs font-semibold text-link"
      >
        {initials(operator.display_name)}
      </span>
      <div className="min-w-0">
        <h3 className="flex flex-wrap items-center gap-1.5 text-sm font-medium">
          <span className="truncate">{operator.display_name}</span>
          <span className={BADGE}>{ROLE_LABELS[operator.role_preset]}</span>
          {!operator.is_active && <span className={BADGE}>Inactive</span>}
        </h3>
        <p className="mt-0.5 truncate text-[13px] text-muted">
          {operator.username}, signs in with {operator.has_pin ? "password or PIN" : "password"}
        </p>
      </div>
    </div>
  );
}
