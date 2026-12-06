import type { ReactNode } from "react";
import { Navigate } from "react-router";

import { PageFrame } from "../../components/PageFrame.tsx";
import { AccessRefused } from "./AccessRefused.tsx";
import { useAuth } from "./authContext.ts";
import type { Permission } from "./permissions.ts";

export interface RouteGuardProps {
  /** The permission this page needs. */
  permission: Permission;
  /** Top-bar title for the refusal, matching the page's own title. */
  title: string;
  /**
   * `refuse` (default) shows "Only Admins can open this page" in the shell.
   * `redirect` sends the visitor to `redirectTo` instead.
   */
  fallback?: "refuse" | "redirect";
  redirectTo?: string;
  children: ReactNode;
}

/**
 * Renders `children` only when the session holds `permission` (NFR-002).
 * Use inside `RequireSession`, which handles signed-out visitors. The server
 * still authorizes every API call; this guard keeps a `Guard` from landing
 * on a blank or broken Admin page.
 */
export function RouteGuard({
  permission,
  title,
  fallback = "refuse",
  redirectTo = "/",
  children,
}: RouteGuardProps) {
  const { can } = useAuth();

  if (can(permission)) {
    return children;
  }
  if (fallback === "redirect") {
    return <Navigate to={redirectTo} replace />;
  }
  return (
    <PageFrame title={title} narrow>
      <AccessRefused permission={permission} />
    </PageFrame>
  );
}
