import { ChevronRight, Search, UserPlus } from "lucide-react";
import { type FormEvent, useState } from "react";

import { formatClockTime } from "../../lib/time.ts";
import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { KioskTextField } from "./FormControls.tsx";
import { errorCopy } from "./visitProblem.ts";
import type { VisitorMatch, VisitorMatches } from "./visitorsApi.ts";

/** The server's search length limit. */
const MAX_QUERY_CHARS = 200;

export interface VisitorSearchStepProps {
  /** The `Guard` already typed details, for example before the connection came back. */
  detailsKept: boolean;
  onSearch(query: string): Promise<VisitorMatches>;
  onSelect(person: VisitorMatch): void;
  /** Nobody in the answer is this `Visitor`. `query` is what was searched. */
  onRegisterNew(query: string): void;
}

/**
 * The first step of the Walk-in `Visitor` drawer (FR-012, FR-4 D4): find the
 * `Visitor` before creating one. The button for a new `Visitor` only appears
 * under the answer to the current search text.
 */
export function VisitorSearchStep({
  detailsKept,
  onSearch,
  onSelect,
  onRegisterNew,
}: VisitorSearchStepProps) {
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [found, setFound] = useState<VisitorMatches | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const text = query.trim();
    if (text === "" || searching) {
      return;
    }
    setSearching(true);
    setFound(null);
    setError(null);
    try {
      setFound(await onSearch(text));
    } catch (caught) {
      setError(errorCopy(caught));
    } finally {
      setSearching(false);
    }
  }

  return (
    <>
      {detailsKept && (
        <Notice tone="info" role="status">
          <p>Search for the Visitor first. The details you typed are kept.</p>
        </Notice>
      )}
      <form onSubmit={handleSubmit} noValidate className="grid gap-3">
        <KioskTextField
          label="Visitor name or contact number"
          hint="Search first. A returning Visitor keeps one record."
          name="visitor-search"
          autoFocus
          maxLength={MAX_QUERY_CHARS}
          readOnly={searching}
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setFound(null);
            setError(null);
          }}
        />
        <button
          type="submit"
          disabled={searching || query.trim() === ""}
          className={`${KIOSK_BUTTON_PRIMARY} justify-self-end disabled:cursor-not-allowed disabled:opacity-50`}
        >
          <Search aria-hidden="true" className="size-4" strokeWidth={2} />
          {searching ? "Searching…" : "Search"}
        </button>
      </form>
      {error && (
        <Notice tone="blocked" role="alert">
          <p>{error}</p>
        </Notice>
      )}
      {found && (
        <SearchAnswer
          found={found}
          onSelect={onSelect}
          onRegisterNew={() => onRegisterNew(query.trim())}
        />
      )}
    </>
  );
}

function SearchAnswer({
  found: { matches, truncated },
  onSelect,
  onRegisterNew,
}: {
  found: VisitorMatches;
  onSelect(person: VisitorMatch): void;
  onRegisterNew(): void;
}) {
  return (
    <div className="grid gap-3">
      <p role="status" className="text-[13px] text-[#aeb4be]">
        {matches.length === 0
          ? "No active Visitor matches."
          : truncated
            ? `Showing the first ${matches.length} Visitors. Type more of the name to narrow it down.`
            : matches.length === 1
              ? "1 Visitor found. Check that it is them."
              : `${matches.length} Visitors found. Pick the right one.`}
      </p>
      {matches.length > 0 && (
        <ul aria-label="Matching Visitors" className="grid gap-1.5">
          {matches.map((person) => (
            <li key={person.person_id}>
              <button
                type="button"
                onClick={() => onSelect(person)}
                className="flex w-full cursor-pointer items-center gap-3 rounded border border-white/12 bg-white/4 px-3 py-2.5 text-left hover:bg-white/10 focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#8dadff]"
              >
                <VisitorSummary person={person} />
                <ChevronRight aria-hidden="true" className="size-4 flex-none text-[#9aa1ad]" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <button type="button" className={`${KIOSK_BUTTON} justify-self-start`} onClick={onRegisterNew}>
        <UserPlus aria-hidden="true" className="size-4" strokeWidth={1.75} />
        {matches.length === 0 ? "Register new Visitor" : "Not listed, register new Visitor"}
      </button>
    </div>
  );
}

/** Enough to tell two `Visitors` apart, without the full contact number (NFR-003). */
export function VisitorSummary({ person }: { person: VisitorMatch }) {
  const details = [
    person.contact_last_four && `Contact ending in ${person.contact_last_four}`,
    person.is_minor && "Minor",
  ].filter(Boolean);
  return (
    <span className="grid min-w-0 flex-1 gap-0.5">
      <span className="text-[15px] font-medium">{person.full_name}</span>
      {details.length > 0 && (
        <span className="text-[13px] text-[#bfc5ce] tabular-nums">{details.join(" · ")}</span>
      )}
      {person.checked_in_since && (
        <span className="text-[13px] text-[#f3d49b]">
          Checked in since {formatClockTime(person.checked_in_since)}
        </span>
      )}
    </span>
  );
}
