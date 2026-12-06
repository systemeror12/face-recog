import { LogOut } from "lucide-react";
import { useState } from "react";

import { useAuth } from "../../features/auth/authContext.ts";
import { ROLE_LABELS } from "../../features/auth/types.ts";
import { Button } from "../Button.tsx";

function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => word[0]?.toUpperCase() ?? "")
    .join("")
    .slice(0, 2);
}

/** Signed-in `Operator` name, role, and Sign out, at the foot of the sidebar. */
export function AccountFooter() {
  const { session, signOut } = useAuth();
  const [signingOut, setSigningOut] = useState(false);

  if (!session) {
    return null;
  }
  const { display_name: name, role_preset: role } = session.operator;

  return (
    <div className="mt-auto flex items-center gap-2.5 p-2">
      <span
        aria-hidden="true"
        className="grid size-7 flex-none place-items-center rounded-full bg-action-soft text-[11.5px] font-semibold text-link"
      >
        {initials(name)}
      </span>
      <div className="min-w-0">
        <p className="truncate text-[13px] font-medium">{name}</p>
        <p className="text-xs text-muted">{ROLE_LABELS[role]}</p>
      </div>
      <Button
        variant="ghost"
        size="sm"
        className="ml-auto w-7 px-0"
        aria-label="Sign out"
        title="Sign out"
        disabled={signingOut}
        onClick={() => {
          setSigningOut(true);
          signOut().catch(() => {
            // Signed out locally either way; the server session idles out.
          });
        }}
      >
        <LogOut aria-hidden="true" className="size-4" strokeWidth={1.75} />
      </Button>
    </div>
  );
}
