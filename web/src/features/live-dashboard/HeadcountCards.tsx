import type { Headcount } from "./realtimeApi.ts";

const CARDS: Array<{ key: keyof Headcount; label: string }> = [
  { key: "present", label: "Present" },
  { key: "students", label: "Students" },
  { key: "personnel", label: "Personnel" },
  { key: "visitors", label: "Visitors" },
];

/** Present headcount, in total and by `Person` type (FR-008). */
export function HeadcountCards({ headcount }: { headcount: Headcount }) {
  return (
    <section aria-label="Present headcount" className="mb-7">
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
        {CARDS.map(({ key, label }) => (
          <div
            key={key}
            role="group"
            aria-label={label}
            className={`rounded-xl border px-4 py-3.5 shadow-xs ${
              key === "present" ? "border-transparent bg-running-soft" : "border-line bg-surface"
            }`}
          >
            <p className="text-[12.5px] font-medium text-muted">{label}</p>
            <p className="mt-1 text-[28px] leading-none font-semibold tabular-nums tracking-tight">
              {headcount[key].toLocaleString()}
            </p>
          </div>
        ))}
      </div>
      <p className="mt-2 px-0.5 text-[12.5px] text-faint">Everyone checked in and not yet checked out today.</p>
    </section>
  );
}
