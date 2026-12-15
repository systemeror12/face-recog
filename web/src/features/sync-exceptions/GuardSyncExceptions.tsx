import type { CSSProperties } from "react";

import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import { SyncExceptionsPanel } from "./SyncExceptionsPanel.tsx";

/** The app's dark tokens (`src/index.css`), because the station is slate in any color scheme. */
const SLATE_TOKENS = {
  "--fr-surface": "#16191e",
  "--fr-subtle": "#1c2026",
  "--fr-line": "rgb(255 255 255 / 0.12)",
  "--fr-line-strong": "rgb(255 255 255 / 0.2)",
  "--fr-ink": "#eceef2",
  "--fr-muted": "#aeb4be",
  "--fr-faint": "#9aa1ad",
  "--fr-action": "#3563d9",
  "--fr-action-hover": "#4471e6",
  "--fr-link": "#8dadff",
  "--fr-running": "#45c495",
  "--fr-pending": "#e3a645",
  "--fr-blocked": "#f2796e",
  "--fr-pending-soft": "color-mix(in srgb, #e3a645 14%, transparent)",
  "--fr-blocked-soft": "color-mix(in srgb, #f2796e 14%, transparent)",
} as CSSProperties;

export interface GuardSyncExceptionsProps {
  kioskId: string;
  credential: ReauthCredential | null;
  offline: boolean;
  checkConnection(): Promise<boolean>;
}

/** {@link SyncExceptionsPanel} for the active `Kiosk`, inside `GuardActionDrawer`. */
export function GuardSyncExceptions(props: GuardSyncExceptionsProps) {
  // The padding keeps focus rings from being cut off by the scroll box.
  return (
    <div style={SLATE_TOKENS} className="-m-1 min-h-0 scheme-dark overflow-y-auto p-1 text-ink">
      <SyncExceptionsPanel {...props} />
    </div>
  );
}
