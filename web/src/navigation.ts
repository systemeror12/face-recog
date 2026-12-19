import {
  Activity,
  AlertTriangle,
  BookText,
  ShieldCheck,
  SlidersHorizontal,
  Users,
  type LucideIcon,
} from "lucide-react";

import type { Permission } from "./features/auth/permissions.ts";

/** Client-side route paths. The Rust server falls back to `index.html` for each. */
export const PATHS = {
  home: "/",
  signIn: "/signin",
  /** The fullscreen station for a `Kiosk` session. */
  kioskStation: "/kiosk",
  liveDashboard: "/live",
  /** Campus-wide Offline Sync Exceptions, linked from the live dashboard. */
  syncExceptions: "/sync-exceptions",
  kioskLauncher: (kioskId: string) => `/kiosks/${encodeURIComponent(kioskId)}`,
  settings: "/settings",
  compliance: "/compliance",
  operators: "/operators",
  audit: "/audit",
} as const;

/**
 * The permission each guarded page needs (NFR-002). The server enforces the
 * same keys on the API routes each page calls.
 */
export const ROUTE_PERMISSIONS = {
  kioskLauncher: "kiosk.activate",
  liveDashboard: "realtime.view",
  /** The server lists every `Kiosk` to an `Admin` only, as `realtime.view` does. */
  syncExceptions: "realtime.view",
  settings: "settings.kiosk.view",
  compliance: "settings.institution.manage",
  operators: "operators.manage",
  audit: "audit.view",
} as const satisfies Record<string, Permission>;

export interface ManageLink {
  to: string;
  label: string;
  permission: Permission;
  icon: LucideIcon;
}

/** Admin links below the `Kiosk` list, hidden without their permission. */
export const MANAGE_LINKS: readonly ManageLink[] = [
  {
    to: PATHS.liveDashboard,
    label: "Live attendance",
    permission: ROUTE_PERMISSIONS.liveDashboard,
    icon: Activity,
  },
  {
    to: PATHS.syncExceptions,
    label: "Sync Exceptions",
    permission: ROUTE_PERMISSIONS.syncExceptions,
    icon: AlertTriangle,
  },
  {
    to: PATHS.settings,
    label: "Kiosk settings",
    permission: ROUTE_PERMISSIONS.settings,
    icon: SlidersHorizontal,
  },
  {
    to: PATHS.compliance,
    label: "DO 003 checklist",
    permission: ROUTE_PERMISSIONS.compliance,
    icon: ShieldCheck,
  },
  {
    to: PATHS.operators,
    label: "Operators",
    permission: ROUTE_PERMISSIONS.operators,
    icon: Users,
  },
  { to: PATHS.audit, label: "Audit Log", permission: ROUTE_PERMISSIONS.audit, icon: BookText },
];
