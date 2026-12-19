import { ChevronRight, RotateCcw, UserPlus } from "lucide-react";

import { KIOSK_BUTTON } from "../kiosk/kioskStyles.ts";
import { personLabel, visibleIdentifiers } from "./labels.ts";
import type { LookupResult, ManualMatch } from "./manualCheckInApi.ts";
import { Notice } from "./Notice.tsx";

export interface LookupResultsProps {
  result: LookupResult;
  onSelect(person: ManualMatch): void;
  onRetry(): void;
  onRegisterVisitor(): void;
}

/**
 * The answer to a lookup (FR-009): active people to pick from, the
 * `"Not currently enrolled"` block that names nobody, or a retry and Walk-in
 * `Visitor` handoff. Never repeats the search text (NFR-003).
 */
export function LookupResults({ result, onSelect, onRetry, onRegisterVisitor }: LookupResultsProps) {
  if (result.status === "inactive") {
    return (
      <Notice tone="blocked" role="alert">
        <p className="font-semibold">{result.message}</p>
        <p>They can't be checked in here.</p>
      </Notice>
    );
  }
  if (result.status === "not_found") {
    return (
      <div className="grid gap-3">
        <Notice tone="info" role="alert">
          <p>{result.message}</p>
        </Notice>
        <div className="flex flex-wrap gap-2">
          <button type="button" className={KIOSK_BUTTON} onClick={onRetry}>
            <RotateCcw aria-hidden="true" className="size-4" strokeWidth={1.75} />
            Try again
          </button>
          <button type="button" className={KIOSK_BUTTON} onClick={onRegisterVisitor}>
            <UserPlus aria-hidden="true" className="size-4" strokeWidth={1.75} />
            Register Walk-in Visitor
          </button>
        </div>
      </div>
    );
  }

  const { matches, truncated, inactive_matches: inactive } = result;
  return (
    <div className="grid gap-3">
      <p role="status" className="text-[13px] text-[#aeb4be]">
        {truncated
          ? `Showing the first ${matches.length} people. Type more of the name to narrow it down.`
          : matches.length === 1
            ? "1 person found. Check that it is them."
            : `${matches.length} people found. Pick the right one.`}
      </p>
      <ul aria-label="Matching people" className="grid gap-1.5">
        {matches.map((person) => (
          <li key={person.person_id}>
            <button
              type="button"
              onClick={() => onSelect(person)}
              className="flex w-full cursor-pointer items-center gap-3 rounded border border-white/12 bg-white/4 px-3 py-2.5 text-left hover:bg-white/10 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#8dadff]"
            >
              <PersonSummary person={person} />
              <ChevronRight aria-hidden="true" className="size-4 flex-none text-[#9aa1ad]" />
            </button>
          </li>
        ))}
      </ul>
      {inactive > 0 && (
        <Notice tone="info" role="note">
          <p>
            {inactive === 1
              ? "1 more match is not currently enrolled, so it isn't listed."
              : `${inactive} more matches are not currently enrolled, so they aren't listed.`}
          </p>
        </Notice>
      )}
    </div>
  );
}

/** Full name, type, and non-`LRN` identifiers, to tell people apart (NFR-003). */
export function PersonSummary({ person }: { person: ManualMatch }) {
  return (
    <span className="grid min-w-0 flex-1 gap-0.5">
      <span className="text-[15px] font-medium">{person.full_name}</span>
      <span className="text-[13px] text-[#bfc5ce]">{personLabel(person)}</span>
      {visibleIdentifiers(person).map((identifier) => (
        <span key={identifier} className="text-[13px] text-[#aeb4be] tabular-nums">
          {identifier}
        </span>
      ))}
    </span>
  );
}
