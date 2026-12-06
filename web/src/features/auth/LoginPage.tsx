import { Clock } from "lucide-react";
import { type FormEvent, useState } from "react";
import { Navigate, useLocation } from "react-router";

import { Brand } from "../../components/Brand.tsx";
import { Button } from "../../components/Button.tsx";
import { Notice } from "../../components/Notice.tsx";
import { ServerStatus } from "../../components/ServerStatus.tsx";
import { TextField } from "../../components/TextField.tsx";
import { isApiError } from "../../lib/api.ts";
import { useCountdown } from "../../lib/useCountdown.ts";
import { useAuth } from "./authContext.ts";
import { destinationAfterSignIn } from "./destination.ts";
import { LockoutNotice } from "./LockoutNotice.tsx";

/** Used when a 429 arrives without a readable `Retry-After`: the first hold step. */
const FALLBACK_LOCKOUT_SECS = 30;

/** Same copy for unknown usernames and wrong passwords, so nothing leaks (NFR-001). */
const INVALID_CREDENTIALS = "Invalid username or password.";

function errorCopy(error: unknown): string {
  if (isApiError(error, "invalid_credentials")) {
    return INVALID_CREDENTIALS;
  }
  if (isApiError(error, "network")) {
    return "The server could not be reached. Check the connection and try again.";
  }
  return "Sign-in failed. Try again in a moment.";
}

/**
 * `Operator` sign-in (NFR-001). No default accounts and no setup route: the
 * first `Admin` comes from `facerecog admin bootstrap` on the server.
 */
export function LoginPage() {
  const { state, signIn } = useAuth();
  const location = useLocation();
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [lockedUntil, setLockedUntil] = useState<number | null>(null);
  const secondsLeft = useCountdown(lockedUntil);
  const locked = secondsLeft > 0;

  if (state.status === "signed_in") {
    return <Navigate to={destinationAfterSignIn(state.session, location.state)} replace />;
  }

  const expired = state.status === "signed_out" && state.reason === "expired";

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (locked || submitting) {
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await signIn({ username: username.trim(), password });
    } catch (caught) {
      setPassword("");
      if (isApiError(caught, "locked_out")) {
        const secs = caught.retryAfterSecs ?? FALLBACK_LOCKOUT_SECS;
        setLockedUntil(Date.now() + Math.max(1, secs) * 1000);
      } else {
        setError(errorCopy(caught));
      }
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <main className="grid min-h-dvh place-items-center px-4 py-8">
      <div className="w-full max-w-[360px]">
        <form onSubmit={handleSubmit} noValidate aria-labelledby="signin-heading">
          <div className="mb-7">
            <Brand />
          </div>
          <h1 id="signin-heading" className="text-[21px] font-semibold tracking-tight">
            Sign in
          </h1>
          <p className="mt-1 mb-[22px] text-muted">For Guards, Registrars, and Admins.</p>

          {expired && !locked && (
            <Notice tone="info" icon={Clock} title="Your session ended." role="status" className="mb-4">
              <p className="text-muted">
                You were signed out after 30 idle minutes, or the session was closed. Sign in to
                continue.
              </p>
            </Notice>
          )}
          {locked && <LockoutNotice secondsLeft={secondsLeft} className="mb-4" />}

          <fieldset disabled={locked || submitting} className="grid gap-3.5">
            <TextField
              label="Username"
              name="username"
              autoComplete="username"
              autoCapitalize="none"
              spellCheck={false}
              required
              value={username}
              onChange={(event) => setUsername(event.target.value)}
            />
            <TextField
              label="Password"
              name="password"
              type="password"
              autoComplete="current-password"
              required
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </fieldset>

          {error && (
            <p role="alert" className="mt-2.5 text-[13px] text-blocked">
              {error}
            </p>
          )}

          <Button
            type="submit"
            variant="primary"
            size="lg"
            block
            className="mt-[18px]"
            disabled={locked || submitting || username.trim() === "" || password === ""}
          >
            {submitting ? "Signing in…" : "Sign in"}
          </Button>

          <p className="mt-5 text-[12.5px] text-muted">
            Forgot your password? Ask an Admin to reset it. The first Admin is created on the
            server with{" "}
            <code className="rounded border border-line bg-subtle px-1 text-xs">
              facerecog admin bootstrap
            </code>
            .
          </p>
        </form>
        <div className="mt-8 border-t border-line pt-3">
          <ServerStatus />
        </div>
      </div>
    </main>
  );
}
