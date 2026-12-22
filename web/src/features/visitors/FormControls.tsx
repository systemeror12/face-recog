import { type ComponentProps, type ReactNode, useEffect, useId, useRef } from "react";

const FOCUS_RING =
  "focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#8dadff]";

function ErrorText({ id, children }: { id: string; children: ReactNode }) {
  return (
    <p id={id} className="mt-1.5 text-[13px] text-[#ffc2bb]">
      {children}
    </p>
  );
}

export interface KioskTextFieldProps
  extends Omit<ComponentProps<"input">, "id" | "className" | "aria-invalid" | "aria-describedby"> {
  label: string;
  hint?: string;
  error?: string;
}

/**
 * A labelled text input on the slate drawer. Autocomplete is off, so the
 * browser doesn't keep a `Visitor`'s details (NFR-004).
 */
export function KioskTextField({ label, hint, error, ...input }: KioskTextFieldProps) {
  const id = useId();
  const noteId = useId();
  return (
    <div className="min-w-0">
      <label htmlFor={id} className="mb-1.5 block text-[13px] font-medium">
        {label}
      </label>
      <input
        id={id}
        autoComplete="off"
        spellCheck={false}
        aria-invalid={error !== undefined}
        aria-describedby={error || hint ? noteId : undefined}
        {...input}
        className={`block h-10 w-full rounded border border-white/20 bg-[#0b0e12] px-3 text-[15px] text-[#f2f4f7] read-only:opacity-60 disabled:opacity-60 aria-invalid:border-[#e0685f] ${FOCUS_RING}`}
      />
      {error ? (
        <ErrorText id={noteId}>{error}</ErrorText>
      ) : (
        hint && (
          <p id={noteId} className="mt-1.5 text-[13px] text-[#aeb4be]">
            {hint}
          </p>
        )
      )}
    </div>
  );
}

export interface KioskChoiceProps<T> {
  legend: string;
  name: string;
  options: ReadonlyArray<{ value: T; label: string }>;
  value: T | null;
  onChange(value: T): void;
  error?: string;
}

/** A row of 1-tap radio buttons on the slate drawer. */
export function KioskChoice<T>({
  legend,
  name,
  options,
  value,
  onChange,
  error,
}: KioskChoiceProps<T>) {
  const errorId = useId();
  return (
    <fieldset className="min-w-0" aria-describedby={error ? errorId : undefined}>
      <legend className="mb-1.5 text-[13px] font-medium">{legend}</legend>
      <div className="flex gap-2">
        {options.map((option) => (
          <label
            key={option.label}
            className="relative flex h-10 flex-1 cursor-pointer items-center justify-center rounded border border-white/14 bg-white/6 px-2 text-center text-[13px] font-medium hover:bg-white/12 has-checked:border-[#8dadff] has-checked:bg-[#8dadff]/16 has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-[#8dadff]"
          >
            <input
              type="radio"
              name={name}
              value={option.label}
              checked={option.value === value}
              onChange={() => onChange(option.value)}
              className="sr-only"
            />
            {option.label}
          </label>
        ))}
      </div>
      {error && <ErrorText id={errorId}>{error}</ErrorText>}
    </fieldset>
  );
}

/**
 * The heading of a later step. It takes the focus when the step appears, so a
 * screen reader reads the new step and not the button that went away.
 */
export function StepHeading({ focus = true, children }: { focus?: boolean; children: ReactNode }) {
  const ref = useRef<HTMLHeadingElement>(null);
  const focusOnMount = useRef(focus);
  useEffect(() => {
    if (focusOnMount.current) {
      ref.current?.focus();
    }
  }, []);
  return (
    <h3 ref={ref} tabIndex={-1} className="text-[15px] font-semibold outline-none">
      {children}
    </h3>
  );
}
