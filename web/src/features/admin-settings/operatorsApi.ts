import { useQuery } from "@tanstack/react-query";

import { apiFetch } from "../../lib/api.ts";
import type { Operator, Permission, RolePreset } from "../auth/index.ts";

/** One `Operator` from `GET /api/admin/operators` (`src/auth/operators.rs`). */
export interface OperatorListItem extends Operator {
  is_active: boolean;
  has_pin: boolean;
  failed_login_attempts: number;
  lockout_tier: number;
  locked_until: string | null;
  /** Whole seconds until the lock lifts, or `null` when not locked. */
  retry_after_secs: number | null;
  /** Stored per-`Operator` switches. */
  overrides: Partial<Record<Permission, boolean>>;
  /** Effective permissions in a dashboard session. */
  permissions: string[];
}

/** Body of `PUT /api/admin/operators/{id}/permissions`. */
export interface OperatorPermissions {
  operator_id: string;
  role_preset: RolePreset;
  overrides: Partial<Record<Permission, boolean>>;
  permissions: string[];
}

export const OPERATORS_QUERY_KEY = ["admin", "operators"] as const;

/** `GET /api/admin/operators`. Needs `operators.manage`. */
export function useOperators() {
  return useQuery({
    queryKey: OPERATORS_QUERY_KEY,
    queryFn: ({ signal }) => apiFetch<OperatorListItem[]>("/api/admin/operators", { signal }),
    refetchInterval: 30_000,
  });
}

/** `POST /api/admin/operators/{id}/unlock`. Audited (NFR-001). */
export function unlockOperator(id: string, reason: string) {
  return apiFetch<unknown>(`/api/admin/operators/${encodeURIComponent(id)}/unlock`, {
    method: "POST",
    json: { reason },
  });
}

/** `PUT /api/admin/operators/{id}/permissions` replaces every switch. Audited (NFR-002). */
export function setOperatorPermissions(
  id: string,
  permissions: Partial<Record<Permission, boolean>>,
  reason: string,
) {
  return apiFetch<OperatorPermissions>(`/api/admin/operators/${encodeURIComponent(id)}/permissions`, {
    method: "PUT",
    json: { permissions, reason },
  });
}
