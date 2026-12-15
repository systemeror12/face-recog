import { Search } from "lucide-react";
import { type FormEvent, type Ref, useId, useState } from "react";

import { KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { shouldConceal } from "./lrn.ts";

/** The server's lookup length limit. */
const MAX_QUERY_CHARS = 200;

export interface QrLookupInputProps {
  value: string;
  hint: string;
  busy: boolean;
  onChange(value: string): void;
  /** The `Guard` pressed Find or Enter, or a QR scanner sent its Enter. */
  onSearch(query: string): void;
  ref?: Ref<HTMLInputElement>;
}

/**
 * The `Manual Check-In` search field (FR-009, FR-3 D2). Takes a typed ID, a
 * name, or a QR string such as `PASS_NO:V-014`, which scanners type like a
 * keyboard. Text that may be an `LRN` turns into dots and stays hidden until
 * the field is empty again (NFR-003, FR-3 D1).
 */
export function QrLookupInput({ value, hint, busy, onChange, onSearch, ref }: QrLookupInputProps) {
  const inputId = useId();
  const hintId = useId();
  const [hidden, setHidden] = useState(false);
  const concealed = value !== "" && (hidden || shouldConceal(value));

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const query = value.trim();
    if (query !== "" && !busy) {
      onSearch(query);
    }
  }

  return (
    <form onSubmit={handleSubmit} noValidate>
      <label htmlFor={inputId} className="mb-1.5 block text-[13px] font-medium">
        ID, name, or QR code
      </label>
      <div className="flex gap-2">
        <input
          id={inputId}
          ref={ref}
          name="manual-check-in-search"
          type={concealed ? "password" : "text"}
          // Not "off": browsers ignore it here and may offer to save the LRN as a password.
          autoComplete="one-time-code"
          autoCapitalize="off"
          spellCheck={false}
          autoFocus
          maxLength={MAX_QUERY_CHARS}
          readOnly={busy}
          aria-describedby={hintId}
          value={value}
          onChange={(event) => {
            const next = event.target.value;
            setHidden(next !== "" && (concealed || shouldConceal(next)));
            onChange(next);
          }}
          className="block h-10 min-w-0 flex-1 rounded border border-white/20 bg-[#0b0e12] px-3 text-[15px] text-[#f2f4f7] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#8dadff]"
        />
        <button
          type="submit"
          disabled={busy || value.trim() === ""}
          className={`${KIOSK_BUTTON_PRIMARY} disabled:cursor-not-allowed disabled:opacity-50`}
        >
          <Search aria-hidden="true" className="size-4" strokeWidth={2} />
          {busy ? "Finding…" : "Find"}
        </button>
      </div>
      <p id={hintId} className="mt-1.5 text-[13px] text-[#aeb4be]">
        {concealed ? "Hidden because this may be an LRN." : hint}
      </p>
    </form>
  );
}
