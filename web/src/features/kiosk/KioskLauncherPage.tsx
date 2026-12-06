import { useParams } from "react-router";

import { UpcomingPage } from "../../components/UpcomingPage.tsx";
import { useKiosks } from "../../lib/kiosks.ts";

/**
 * `/kiosks/:kioskId`, guarded by `kiosk.activate` in a dashboard session.
 * Placeholder for the `Kiosk` launcher.
 */
export function KioskLauncherPage() {
  const { kioskId } = useParams<{ kioskId: string }>();
  const kiosks = useKiosks(true);
  const kiosk = kiosks.data?.find((item) => item.id === kioskId);
  return (
    <UpcomingPage
      title={kiosk?.name ?? "Kiosk"}
      description="Set up this Kiosk on this device. Launching stays signed in for up to 16 hours."
    />
  );
}
