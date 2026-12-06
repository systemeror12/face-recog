import { Brand } from "../Brand.tsx";
import { AccountFooter } from "./AccountFooter.tsx";
import { KioskNav } from "./KioskNav.tsx";
import { ManageNav } from "./ManageNav.tsx";

/** The dashboard sidebar: brand, `Kiosk` list, admin links, and account. */
export function Sidebar() {
  return (
    <aside
      aria-label="Sidebar"
      className="flex min-w-0 flex-col gap-4 border-b border-line bg-sidebar p-3 lg:sticky lg:top-0 lg:h-dvh lg:gap-[18px] lg:overflow-auto lg:border-r lg:border-b-0 lg:px-2.5 lg:pt-3.5 lg:pb-4"
    >
      <div className="px-1.5 py-1">
        <Brand />
      </div>
      <KioskNav />
      <ManageNav />
      <AccountFooter />
    </aside>
  );
}
