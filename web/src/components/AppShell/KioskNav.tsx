import type { ReactNode } from "react";
import { NavLink } from "react-router";

import { useAuth } from "../../features/auth/authContext.ts";
import { type Kiosk, useKiosks } from "../../lib/kiosks.ts";
import { formatClockTime } from "../../lib/time.ts";
import { PATHS, ROUTE_PERMISSIONS } from "../../navigation.ts";
import { StatusDot } from "../StatusDot.tsx";
import { NAV_HEADING, NAV_LIST, NAV_ROW } from "./navStyles.ts";

function kioskSubtitle(kiosk: Kiosk): string {
  if (!kiosk.is_active) {
    return "Turned off";
  }
  if (!kiosk.active_session) {
    return "Not running";
  }
  const since = formatClockTime(kiosk.active_session.activated_at);
  const by = kiosk.active_session.operator.display_name;
  return since ? `${by}, since ${since}` : by;
}

function NavMessage({ children }: { children: ReactNode }) {
  return <p className="px-2.5 py-1.5 text-[12.5px] text-muted">{children}</p>;
}

/**
 * The live `Kiosk` list from `GET /api/kiosks`. Hidden for sessions without
 * `kiosk.activate`, which the server would refuse anyway.
 */
export function KioskNav() {
  const { can } = useAuth();
  const allowed = can(ROUTE_PERMISSIONS.kioskLauncher);
  const kiosks = useKiosks(allowed);

  if (!allowed) {
    return null;
  }

  const list = kiosks.data ?? [];
  const running = list.filter((kiosk) => kiosk.active_session !== null).length;

  return (
    <nav aria-label="Kiosks" aria-busy={kiosks.isPending}>
      <h2 className={NAV_HEADING}>
        Kiosks
        {kiosks.isSuccess && list.length > 0 && (
          <span className="tabular-nums">
            {running} of {list.length} running
          </span>
        )}
      </h2>
      {kiosks.isPending && <NavMessage>Loading Kiosks…</NavMessage>}
      {kiosks.isError && (
        <div className="flex items-center gap-2 px-2.5 py-1.5 text-[12.5px] text-muted">
          <span role="alert">Couldn't load Kiosks.</span>
          <button
            type="button"
            className="cursor-pointer font-medium text-link hover:underline"
            onClick={() => void kiosks.refetch()}
          >
            Try again
          </button>
        </div>
      )}
      {kiosks.isSuccess && list.length === 0 && (
        <NavMessage>No Kiosks yet. An Admin adds them in Kiosk settings.</NavMessage>
      )}
      {list.length > 0 && (
        <ul className={NAV_LIST}>
          {list.map((kiosk) => (
            <li key={kiosk.id} className="flex-none lg:flex-auto">
              <NavLink
                to={PATHS.kioskLauncher(kiosk.id)}
                className={`grid min-w-[150px] grid-cols-[8px_minmax(0,1fr)] items-center gap-x-2.5 gap-y-1 px-2.5 py-2 ${NAV_ROW}`}
              >
                <StatusDot tone={kiosk.active_session ? "running" : "idle"} />
                <span className="truncate text-[13.5px] font-medium">{kiosk.name}</span>
                <span className="col-start-2 truncate text-xs text-muted">
                  {kioskSubtitle(kiosk)}
                </span>
              </NavLink>
            </li>
          ))}
        </ul>
      )}
    </nav>
  );
}
