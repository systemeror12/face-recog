import { Lock } from "lucide-react";
import { Link } from "react-router";

import { EmptyState } from "../../components/EmptyState.tsx";
import { PATHS } from "../../navigation.ts";
import { useAuth } from "./authContext.ts";
import { isAdminOnly, type Permission } from "./permissions.ts";
import { ROLE_LABELS } from "./types.ts";

/**
 * Shown in place of a page the session may not open (NFR-002). The page's
 * own content and API calls never run, so nothing from it is shown.
 */
export function AccessRefused({ permission }: { permission: Permission }) {
  const { session } = useAuth();
  const role = session ? ROLE_LABELS[session.operator.role_preset] : "an Operator";
  const title = isAdminOnly(permission)
    ? "Only Admins can open this page"
    : "Your account can't open this page";

  return (
    <EmptyState
      icon={Lock}
      title={title}
      action={
        <Link
          to={PATHS.home}
          className="inline-flex h-8 items-center rounded-lg border border-line-strong bg-surface px-3 text-[13.5px] font-medium text-ink shadow-xs hover:bg-subtle"
        >
          Back to home
        </Link>
      }
    >
      <p>
        You're signed in as {role}. The server refuses this page for your account, so nothing here
        is shown. Ask an Admin if you need access.
      </p>
    </EmptyState>
  );
}
