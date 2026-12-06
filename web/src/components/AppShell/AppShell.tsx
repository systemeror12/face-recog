import { Outlet } from "react-router";

import { Sidebar } from "./Sidebar.tsx";

/**
 * Dashboard layout from FR-1 round 3, variant B: the sidebar with the live
 * `Kiosk` list and admin links, and the routed page beside it. Each page
 * renders its own `PageFrame` for the top bar and body.
 */
export function AppShell() {
  return (
    <div className="grid min-h-dvh lg:grid-cols-[280px_minmax(0,1fr)]">
      <Sidebar />
      <div className="min-w-0">
        <Outlet />
      </div>
    </div>
  );
}
