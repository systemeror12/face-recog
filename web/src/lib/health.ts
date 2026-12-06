/** Server health as reported by the Rust backend's `/health` probe. */
export type HealthState =
  | { kind: "checking" }
  | { kind: "online"; version: string }
  | { kind: "degraded"; version: string }
  | { kind: "unreachable" };

interface HealthBody {
  status?: unknown;
  database?: unknown;
  version?: unknown;
}

/** Calls `/health` and maps the response to a display state. Never throws. */
export async function fetchHealth(signal?: AbortSignal): Promise<HealthState> {
  try {
    const response = await fetch("/health", {
      headers: { Accept: "application/json" },
      signal,
    });
    const body = (await response.json().catch(() => ({}))) as HealthBody;
    const version = typeof body.version === "string" ? body.version : "unknown";
    if (response.ok && body.status === "ok" && body.database === "ok") {
      return { kind: "online", version };
    }
    if (body.status === "degraded") {
      return { kind: "degraded", version };
    }
    return { kind: "unreachable" };
  } catch (error) {
    if (signal?.aborted) {
      throw error;
    }
    return { kind: "unreachable" };
  }
}
