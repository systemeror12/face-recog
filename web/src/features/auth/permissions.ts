/**
 * `Operator` permission keys, mirroring `src/auth/rbac.rs` (NFR-002).
 *
 * The server authorizes every request. The SPA uses these keys only to hide
 * links and to show a clear refusal instead of a blank page.
 */
export const PERMISSIONS = [
  "people.manage",
  "attendance.manage",
  "reports.export",
  "kiosk.activate",
  "kiosk.control",
  "kiosk.undo",
  "kiosk.manual_check_in",
  "kiosk.visitor_register",
  "settings.kiosk.view",
  "settings.kiosk.manage",
  "settings.institution.manage",
  "operators.manage",
  "audit.view",
  "realtime.view",
] as const;

export type Permission = (typeof PERMISSIONS)[number];

/** Permissions only the `Admin` preset may hold (`Permission::is_admin_only`). */
export const ADMIN_ONLY_PERMISSIONS: ReadonlySet<Permission> = new Set<Permission>([
  "settings.kiosk.manage",
  "settings.institution.manage",
  "operators.manage",
  "audit.view",
  "realtime.view",
]);

export function isAdminOnly(permission: Permission): boolean {
  return ADMIN_ONLY_PERMISSIONS.has(permission);
}
