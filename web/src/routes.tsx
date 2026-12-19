import type { RouteObject } from "react-router";

import { AppShell } from "./components/AppShell/index.ts";
import {
  AuditLogPage,
  ComplianceChecklistPage,
  KioskSettingsPage,
  OperatorsPage,
} from "./features/admin-settings/index.ts";
import { LoginPage, RequireSession, RouteGuard } from "./features/auth/index.ts";
import { HomePage } from "./features/home/HomePage.tsx";
import { NotFoundPage } from "./features/home/NotFoundPage.tsx";
import { KioskLauncherPage, KioskStationPage } from "./features/kiosk/index.ts";
import { LiveDashboardPage, SyncExceptionsPage } from "./features/live-dashboard/index.ts";
import { PATHS, ROUTE_PERMISSIONS } from "./navigation.ts";

/**
 * Every client-side route (NFR-001, NFR-002). Feature pages come from their
 * folder's `index.ts`, so later features replace pages without editing this
 * file. The Rust server serves `index.html` for every non-API path, so
 * direct loads and reloads reach these routes.
 */
export const appRoutes: RouteObject[] = [
  { path: PATHS.signIn, element: <LoginPage /> },
  {
    path: PATHS.kioskStation,
    element: (
      <RequireSession kind="kiosk">
        <KioskStationPage />
      </RequireSession>
    ),
  },
  {
    path: PATHS.home,
    element: (
      <RequireSession kind="dashboard">
        <AppShell />
      </RequireSession>
    ),
    children: [
      { index: true, element: <HomePage /> },
      {
        path: "kiosks/:kioskId",
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.kioskLauncher} title="Kiosk">
            <KioskLauncherPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.liveDashboard.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.liveDashboard} title="Live attendance">
            <LiveDashboardPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.syncExceptions.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.syncExceptions} title="Offline Sync Exceptions">
            <SyncExceptionsPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.settings.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.settings} title="Kiosk settings">
            <KioskSettingsPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.compliance.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.compliance} title="DO 003 checklist">
            <ComplianceChecklistPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.operators.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.operators} title="Operators">
            <OperatorsPage />
          </RouteGuard>
        ),
      },
      {
        path: PATHS.audit.slice(1),
        element: (
          <RouteGuard permission={ROUTE_PERMISSIONS.audit} title="Audit Log">
            <AuditLogPage />
          </RouteGuard>
        ),
      },
      { path: "*", element: <NotFoundPage /> },
    ],
  },
];
