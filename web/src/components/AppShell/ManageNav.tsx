import { NavLink } from "react-router";

import { useAuth } from "../../features/auth/authContext.ts";
import { MANAGE_LINKS } from "../../navigation.ts";
import { NAV_HEADING, NAV_LIST, NAV_ROW } from "./navStyles.ts";

/**
 * Admin links below the `Kiosk` list. Each link needs its page's permission,
 * so a `Guard` sees only Kiosk settings (read-only) and no Admin-only links.
 */
export function ManageNav() {
  const { can } = useAuth();
  const links = MANAGE_LINKS.filter((link) => can(link.permission));

  if (links.length === 0) {
    return null;
  }

  return (
    <nav aria-label="Manage">
      <h2 className={NAV_HEADING}>Manage</h2>
      <ul className={NAV_LIST}>
        {links.map(({ to, label, icon: Icon }) => (
          <li key={to} className="flex-none lg:flex-auto">
            <NavLink
              to={to}
              className={`flex h-8 items-center gap-2.5 px-2.5 text-[13.5px] font-medium whitespace-nowrap ${NAV_ROW}`}
            >
              <Icon aria-hidden="true" className="size-4 text-muted" strokeWidth={1.75} />
              {label}
            </NavLink>
          </li>
        ))}
      </ul>
    </nav>
  );
}
