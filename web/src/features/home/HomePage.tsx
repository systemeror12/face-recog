import { Activity, Hand } from "lucide-react";
import { Link } from "react-router";

import { EmptyState } from "../../components/EmptyState.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { PATHS, ROUTE_PERMISSIONS } from "../../navigation.ts";
import { useAuth } from "../auth/authContext.ts";

/** Dashboard landing page at `/`. */
export function HomePage() {
  const { session, can } = useAuth();
  const name = session?.operator.display_name ?? "";
  const live = can(ROUTE_PERMISSIONS.liveDashboard);
  return (
    <PageFrame title="Home" narrow>
      <EmptyState
        icon={Hand}
        title={`Welcome, ${name}`}
        action={
          live && (
            <Link
              to={PATHS.liveDashboard}
              className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-action bg-action px-3 text-[13.5px] font-medium text-white shadow-xs hover:border-action-hover hover:bg-action-hover"
            >
              <Activity aria-hidden="true" className="size-4" strokeWidth={1.75} />
              Open live attendance
            </Link>
          )
        }
      >
        {live && <p>See today's check-ins, present headcount, and spoof alerts as they happen.</p>}
        {can(ROUTE_PERMISSIONS.kioskLauncher) ? (
          <p>Pick a Kiosk in the sidebar to set it up on this device.</p>
        ) : (
          !live && <p>More pages for your role arrive in upcoming releases.</p>
        )}
      </EmptyState>
    </PageFrame>
  );
}
