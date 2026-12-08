import { isAdminOnly, PERMISSIONS, type Permission } from "../auth/index.ts";

/** Plain names for each permission switch. */
export const PERMISSION_LABELS: Record<Permission, string> = {
  "people.manage": "Manage People",
  "attendance.manage": "Correct Attendance Records",
  "reports.export": "Export Reports",
  "kiosk.activate": "Activate Kiosks",
  "kiosk.control": "Control Kiosks",
  "kiosk.undo": "Guard Undo",
  "kiosk.manual_check_in": "Manual Check-In",
  "kiosk.visitor_register": "Register walk-in Visitors",
  "settings.kiosk.view": "View Kiosk settings",
  "settings.kiosk.manage": "Change Kiosk settings",
  "settings.institution.manage": "Change the DO 003 checklist",
  "operators.manage": "Manage Operators",
  "audit.view": "View the Audit Log",
  "realtime.view": "View live attendance",
};

/** Switches an `Admin` can set on a `Registrar` or `Guard`. Admin-only permissions stay fixed. */
export const SWITCHABLE_PERMISSIONS: Permission[] = PERMISSIONS.filter((key) => !isAdminOnly(key));
