import { type FormEvent, useId, useState } from "react";

import { Button } from "../../components/Button.tsx";
import { TextField } from "../../components/TextField.tsx";
import { isApiError } from "../../lib/api.ts";
import { useCountdown } from "../../lib/useCountdown.ts";
import { LockoutNotice, ROLE_LABELS, useAuth } from "../auth/index.ts";
import type { ReauthCredential } from "./kioskApi.ts";
import { ModalFrame } from "./ModalFrame.tsx";

/** Used when a 429 arrives without a readable `Retry-After`: the first hold step. */
const FALLBACK_LOCKOUT_SECS = 30;
const PIN_LENGTH = 6;

type Method = "pin" | "password";

export interface ReauthModalProps {
  title: string;
  description: string;
  confirmLabel?: string;
  /**
   * Sends the secret to the station control route. Resolve on success (the
   * caller closes the modal), or throw the `ApiError`.
   */
  onSubmit(credential: ReauthCredential): Promise<void>;
  onCancel(): void;
}

function errorCopy(error: unknown, method: Method): string {
  if (isApiError(error, "reauth_failed")) {
    return method === "pin" ? "That PIN is wrong." : "That password is wrong.";
  }
  if (isApiError(error, "forbidden")) {
    return "This Operator can't do that. Ask an Admin to allow it.";
  }
  if (isApiError(error, "validation") || isApiError(error, "conflict")) {
    return error.message;
  }
  if (isApiError(error, "network")) {
    return "The server could not be reached. Check the connection and try again.";
  }
  if (isApiError(error, "unauthorized")) {
    return "This Kiosk session has ended.";
  }
  return "That didn't work. Try again in a moment.";
}

function initials(name: string): string {
  return name
    .split(/\s+/)
    .filter(Boolean)
    .slice(0, 2)
    .map((part) => part[0]?.toUpperCase() ?? "")
    .join("");
}

/**
 * `Operator` password or PIN re-authentication for station controls
 * (NFR-002): exiting the `Kiosk`, changing its mode, and Guard rail actions
 * on an `Unattended` `Kiosk`. Shows wrong-secret feedback and the server's
 * progressive lockout. A bottom sheet on phones.
 */
export function ReauthModal({
  title,
  description,
  confirmLabel = "Confirm",
  onSubmit,
  onCancel,
}: ReauthModalProps) {
  const { session } = useAuth();
  const headingId = useId();
  const descriptionId = useId();
  const hasPin = session?.has_pin ?? false;
  const [method, setMethod] = useState<Method>(hasPin ? "pin" : "password");
  const [secret, setSecret] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lockedUntil, setLockedUntil] = useState<number | null>(null);
  const secondsLeft = useCountdown(lockedUntil);
  const locked = secondsLeft > 0;

  const ready = method === "pin" ? secret.length === PIN_LENGTH : secret !== "";

  function chooseMethod(next: Method) {
    setMethod(next);
    setSecret("");
    setError(null);
  }

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!ready || locked || submitting) {
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await onSubmit(method === "pin" ? { pin: secret } : { password: secret });
    } catch (caught) {
      setSecret("");
      if (isApiError(caught, "locked_out")) {
        const secs = caught.retryAfterSecs ?? FALLBACK_LOCKOUT_SECS;
        setLockedUntil(Date.now() + Math.max(1, secs) * 1000);
      } else {
        setError(errorCopy(caught, method));
      }
    } finally {
      setSubmitting(false);
    }
  }

  const operator = session?.operator;

  return (
    <ModalFrame labelledBy={headingId} describedBy={descriptionId}>
      <form onSubmit={handleSubmit} noValidate>
        <h2 id={headingId} className="text-[17px] font-semibold tracking-tight">
          {title}
        </h2>
        <p id={descriptionId} className="mt-1 text-[13.5px] text-muted">
          {description}
        </p>

        {operator && (
          <div className="mt-4 flex flex-wrap items-center gap-3 rounded-[10px] border border-line bg-subtle px-3 py-2.5">
            <span
              aria-hidden="true"
              className="grid size-8 flex-none place-items-center rounded-full bg-action-soft text-xs font-semibold text-link"
            >
              {initials(operator.display_name)}
            </span>
            <div className="min-w-0">
              <p className="truncate text-[13.5px] font-semibold">{operator.display_name}</p>
              <p className="text-xs text-muted">{ROLE_LABELS[operator.role_preset]}</p>
            </div>
            {hasPin && (
              <div
                role="group"
                aria-label="Confirm with"
                className="ml-auto inline-flex rounded-lg border border-line-strong bg-surface p-0.5"
              >
                {(["pin", "password"] as const).map((option) => (
                  <button
                    key={option}
                    type="button"
                    aria-pressed={method === option}
                    onClick={() => chooseMethod(option)}
                    className="h-7 cursor-pointer rounded-md px-2.5 text-[12.5px] font-medium text-muted aria-pressed:bg-action aria-pressed:text-white"
                  >
                    {option === "pin" ? "PIN" : "Password"}
                  </button>
                ))}
              </div>
            )}
          </div>
        )}

        {locked ? (
          <LockoutNotice secondsLeft={secondsLeft} title="This account is on hold" className="mt-4" />
        ) : method === "pin" ? (
          <TextField
            key="pin"
            label="6-digit PIN"
            name="pin"
            type="password"
            inputMode="numeric"
            pattern="[0-9]*"
            maxLength={PIN_LENGTH}
            autoComplete="off"
            autoFocus
            disabled={submitting}
            className="mt-4"
            value={secret}
            onChange={(event) =>
              setSecret(event.target.value.replace(/\D/g, "").slice(0, PIN_LENGTH))
            }
          />
        ) : (
          <TextField
            key="password"
            label="Password"
            name="password"
            type="password"
            autoComplete="current-password"
            autoFocus
            disabled={submitting}
            className="mt-4"
            value={secret}
            onChange={(event) => setSecret(event.target.value)}
          />
        )}

        {error && !locked && (
          <p role="alert" className="mt-2.5 text-[13px] text-blocked">
            {error}
          </p>
        )}
        <p className="mt-2.5 text-xs text-muted">
          Your PIN and password share one count of wrong tries.
        </p>

        <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
          <Button variant="ghost" size="lg" onClick={onCancel} disabled={submitting}>
            Cancel
          </Button>
          <Button
            type="submit"
            variant="primary"
            size="lg"
            disabled={!ready || locked || submitting}
          >
            {submitting ? "Checking…" : confirmLabel}
          </Button>
        </div>
      </form>
    </ModalFrame>
  );
}
