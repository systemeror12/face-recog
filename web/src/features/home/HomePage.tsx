import { Hand } from "lucide-react";

import { EmptyState } from "../../components/EmptyState.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { ROUTE_PERMISSIONS } from "../../navigation.ts";
import { useAuth } from "../auth/authContext.ts";

/** Dashboard landing page at `/`. */
export function HomePage() {
  const { session, can } = useAuth();
  const name = session?.operator.display_name ?? "";
  return (
    <PageFrame title="Home" narrow>
      <EmptyState icon={Hand} title={`Welcome, ${name}`}>
        {can(ROUTE_PERMISSIONS.kioskLauncher) ? (
          <p>Pick a Kiosk in the sidebar to set it up on this device.</p>
        ) : (
          <p>More pages for your role arrive in upcoming releases.</p>
        )}
      </EmptyState>
    </PageFrame>
  );
}
