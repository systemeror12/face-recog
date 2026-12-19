import { Ban, ChevronRight, Info, Search } from "lucide-react";
import { type FormEvent, useState } from "react";

import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import { personLabel, visibleIdentifiers } from "../manual-checkin/labels.ts";
import { shouldConceal } from "../manual-checkin/lrn.ts";
import type { LookupResult, ManualMatch } from "../manual-checkin/manualCheckInApi.ts";
import { ConcealedInput } from "./ConcealedInput.tsx";
import { errorCopy } from "./labels.ts";
import {
  AuditTextField,
  ResolutionError,
  ResolutionFooter,
  type ResolutionFormProps,
} from "./ResolutionFields.tsx";

/** The server's lookup length limit. */
const MAX_QUERY_CHARS = 200;

export interface MatchFormProps extends ResolutionFormProps {
  /** A walk-in entry only matches a `Visitor`. */
  walkIn: boolean;
  lookup(query: string): Promise<LookupResult>;
}

/**
 * **Match to existing active `Person`** (FR-010, NFR-003, FR-3 D4): find the
 * `Person`, then confirm with an optional note.
 */
export function MatchForm({ walkIn, lookup, pending, error, onSubmit, onCancel }: MatchFormProps) {
  const [person, setPerson] = useState<ManualMatch | null>(null);
  const [note, setNote] = useState("");

  if (!person) {
    return <PersonSearch walkIn={walkIn} lookup={lookup} onSelect={setPerson} onCancel={onCancel} />;
  }
  return (
    <form
      noValidate
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit({ action: "match", personId: person.person_id, note });
      }}
    >
      <div className="flex items-center gap-3 rounded-[10px] border border-line bg-subtle px-3 py-2.5">
        <PersonSummary person={person} />
        <Button size="sm" onClick={() => setPerson(null)} disabled={pending}>
          Change
        </Button>
      </div>
      <p className="text-[13.5px] text-muted">
        The entry is recorded for this Person at its captured time.
      </p>
      <AuditTextField
        label="Audit Log note (optional)"
        autoFocus
        value={note}
        onChange={setNote}
        disabled={pending}
      />
      <ResolutionFooter confirmLabel="Match and record" pending={pending} error={error} onCancel={onCancel} />
    </form>
  );
}

interface PersonSearchProps {
  walkIn: boolean;
  lookup(query: string): Promise<LookupResult>;
  onSelect(person: ManualMatch): void;
  onCancel(): void;
}

/** Finds active people by ID, name, or QR code. Never shows the search text again. */
function PersonSearch({ walkIn, lookup, onSelect, onCancel }: PersonSearchProps) {
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [result, setResult] = useState<LookupResult | null>(null);
  const [error, setError] = useState<string | null>(null);

  async function search(event: FormEvent) {
    event.preventDefault();
    const text = query.trim();
    if (text === "" || searching) {
      return;
    }
    setSearching(true);
    setResult(null);
    setError(null);
    try {
      setResult(await lookup(text));
      // Don't keep an LRN around once it has been used (NFR-003).
      if (shouldConceal(text)) {
        setQuery("");
      }
    } catch (caught) {
      setError(errorCopy(caught));
    } finally {
      setSearching(false);
    }
  }

  return (
    <div className="grid gap-4">
      <form noValidate onSubmit={(event) => void search(event)} className="grid gap-3">
        <ConcealedInput
          label="ID, name, or QR code"
          name="match-search"
          hint={walkIn ? "A walk-in entry only matches a Visitor." : "Only active people are listed."}
          autoFocus
          maxLength={MAX_QUERY_CHARS}
          readOnly={searching}
          value={query}
          onChange={(next) => {
            setQuery(next);
            setResult(null);
            setError(null);
          }}
        />
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onCancel}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" disabled={searching || query.trim() === ""}>
            <Search aria-hidden="true" className="size-4" strokeWidth={2} />
            {searching ? "Finding…" : "Find"}
          </Button>
        </div>
      </form>
      <ResolutionError error={error} />
      {result && <SearchAnswer result={result} onSelect={onSelect} />}
    </div>
  );
}

function SearchAnswer({ result, onSelect }: { result: LookupResult; onSelect(person: ManualMatch): void }) {
  if (result.status !== "found") {
    const inactive = result.status === "inactive";
    return (
      <Notice tone={inactive ? "stop" : "neutral"} icon={inactive ? Ban : Info} role="alert" title={result.message}>
        {inactive && <p>The entry can't be matched to them.</p>}
      </Notice>
    );
  }
  const { matches, truncated, inactive_matches: inactive } = result;
  return (
    <div className="grid gap-2">
      <p role="status" className="text-[13px] text-muted">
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
              className="flex w-full cursor-pointer items-center gap-3 rounded-[10px] border border-line bg-surface px-3 py-2.5 text-left hover:bg-subtle"
            >
              <PersonSummary person={person} />
              <ChevronRight aria-hidden="true" className="size-4 flex-none text-faint" />
            </button>
          </li>
        ))}
      </ul>
      {inactive > 0 && (
        <p className="text-[13px] text-muted">
          {inactive === 1
            ? "1 more match is not currently enrolled, so it isn't listed."
            : `${inactive} more matches are not currently enrolled, so they aren't listed.`}
        </p>
      )}
    </div>
  );
}

/** Full name, type, and non-`LRN` identifiers, to tell people apart (NFR-003). */
function PersonSummary({ person }: { person: ManualMatch }) {
  return (
    <span className="grid min-w-0 flex-1 gap-0.5 text-[13px]">
      <span className="text-sm font-medium">{person.full_name}</span>
      <span className="text-muted">{personLabel(person)}</span>
      {visibleIdentifiers(person).map((identifier) => (
        <span key={identifier} className="text-muted tabular-nums">
          {identifier}
        </span>
      ))}
    </span>
  );
}
