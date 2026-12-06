import { Lock } from "lucide-react";

import { Notice } from "../../components/Notice.tsx";
import { UpcomingPage } from "../../components/UpcomingPage.tsx";
import { useAuth } from "../auth/authContext.ts";

/**
 * `/settings`, guarded by `settings.kiosk.view`. Placeholder until the
 * Admin settings screen lands. A `Guard` sees it read-only.
 */
export function KioskSettingsPage() {
  const { can } = useAuth();
  return (
    <UpcomingPage
      title="Kiosk settings"
      description="These apply to every Kiosk once saved. Running Kiosks pick up changes right away."
    >
      {!can("settings.kiosk.manage") && (
        <Notice
          tone="info"
          icon={Lock}
          title="You can view these settings but not change them."
          className="mb-5"
        >
          <p className="text-muted">Only Admins can change Kiosk settings.</p>
        </Notice>
      )}
    </UpcomingPage>
  );
}
