import type { Permission } from "./permissions.ts";

/** `Operator` role presets (`operators.role_preset`). */
export type RolePreset = "admin" | "registrar" | "guard";

export const ROLE_LABELS: Record<RolePreset, string> = {
  admin: "Admin",
  registrar: "Registrar",
  guard: "Guard",
};

/** Public view of an `Operator` (`OperatorSummary`). */
export interface Operator {
  id: string;
  username: string;
  display_name: string;
  role_preset: RolePreset;
  last_login_at: string | null;
}

/** `dashboard` for sign-in sessions, `kiosk` after `Kiosk` activation. */
export type SessionKind = "dashboard" | "kiosk";

export interface SessionInfo {
  kind: SessionKind;
  idle_expires_at: string;
  absolute_expires_at: string;
}

/** Body of `POST /api/auth/login` and `GET /api/auth/me`. */
export interface SessionResponse {
  operator: Operator;
  session: SessionInfo;
  /** Permission keys this session may use. Unknown future keys pass through. */
  permissions: Array<Permission | (string & {})>;
  has_pin: boolean;
}

export interface Credentials {
  username: string;
  password: string;
}

/** Why the SPA shows sign-in. `expired` covers idle and revoked sessions. */
export type SignedOutReason = "initial" | "signed_out" | "expired";

export type AuthState =
  | { status: "loading" }
  | { status: "signed_out"; reason: SignedOutReason }
  | { status: "signed_in"; session: SessionResponse };
