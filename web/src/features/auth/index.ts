/**
 * `Operator` sign-in, session state, and route guards (NFR-001, NFR-002).
 * Later features import from here rather than from individual files.
 */
export { AccessRefused } from "./AccessRefused.tsx";
export { AuthProvider } from "./AuthProvider.tsx";
export { useAuth, type AuthContextValue } from "./authContext.ts";
export { destinationAfterSignIn, homePathFor } from "./destination.ts";
export { LockoutNotice, type LockoutNoticeProps } from "./LockoutNotice.tsx";
export { LoginPage } from "./LoginPage.tsx";
export {
  ADMIN_ONLY_PERMISSIONS,
  isAdminOnly,
  PERMISSIONS,
  type Permission,
} from "./permissions.ts";
export { RequireSession, type RequireSessionProps } from "./RequireSession.tsx";
export { RouteGuard, type RouteGuardProps } from "./RouteGuard.tsx";
export {
  ROLE_LABELS,
  type AuthState,
  type Credentials,
  type Operator,
  type RolePreset,
  type SessionInfo,
  type SessionKind,
  type SessionResponse,
  type SignedOutReason,
} from "./types.ts";
export { DASHBOARD_IDLE_MS } from "./useIdleExpiry.ts";
