import type { ReactNode } from "react";

export interface PageFrameProps {
  /** Short title in the sticky top bar. */
  title: string;
  /** Top-bar actions, such as Save and Discard when there are unsaved changes. */
  actions?: ReactNode;
  /** Narrow column for settings-style pages. */
  narrow?: boolean;
  children: ReactNode;
}

/**
 * The right-hand column of the `AppShell`: a sticky top bar and the page body.
 * Every page inside the shell renders one, so each owns its title and actions.
 */
export function PageFrame({ title, actions, narrow = false, children }: PageFrameProps) {
  return (
    <>
      <div className="sticky top-0 z-10 flex min-h-[52px] items-center gap-2.5 border-b border-line bg-canvas/85 px-6 py-2 backdrop-blur-md">
        <p className="text-[15px] font-semibold">{title}</p>
        {actions && <div className="ml-auto flex items-center gap-2">{actions}</div>}
      </div>
      <main
        id="main"
        tabIndex={-1}
        className={`mx-auto w-full px-4 pt-5 pb-24 focus:outline-none sm:px-8 sm:pt-7 ${narrow ? "max-w-[820px]" : "max-w-[1040px]"}`}
      >
        {children}
      </main>
    </>
  );
}
