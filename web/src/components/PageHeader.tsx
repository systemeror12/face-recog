import type { ReactNode } from "react";

/** Page heading with an optional one-line description. */
export function PageHeader({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <header className="mb-6">
      <h1 className="text-[21px] leading-tight font-semibold tracking-tight">{title}</h1>
      {children && <p className="mt-1 max-w-[64ch] text-muted">{children}</p>}
    </header>
  );
}
