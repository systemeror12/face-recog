import { vi } from "vitest";

export interface MockReply {
  status?: number;
  body?: unknown;
  headers?: Record<string, string>;
}

export type MockHandler = MockReply | ((request: Request) => MockReply | Promise<MockReply>);

/** Routes keyed as `"METHOD /path"`, for example `"POST /api/auth/login"`. */
export type MockRoutes = Record<string, MockHandler>;

const HEALTH_OK: MockReply = { body: { status: "ok", database: "ok", version: "0.1.0" } };
const SIGNED_OUT: MockReply = {
  status: 401,
  body: { error: "unauthorized", message: "Sign in to continue." },
};

function toResponse(reply: MockReply): Response {
  const status = reply.status ?? 200;
  const hasBody = reply.body !== undefined && status !== 204;
  return new Response(hasBody ? JSON.stringify(reply.body) : null, {
    status,
    headers: { "Content-Type": "application/json", ...reply.headers },
  });
}

/**
 * Stubs `fetch` with a route table. `/health` answers online and
 * `GET /api/auth/me` answers 401 unless overridden. Unknown routes answer
 * JSON 404. Returns the mock so tests can inspect calls.
 */
export function mockApi(routes: MockRoutes = {}) {
  const table: MockRoutes = {
    "GET /health": HEALTH_OK,
    "GET /api/auth/me": SIGNED_OUT,
    ...routes,
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const request = new Request(new URL(String(input), "http://localhost"), init);
    const key = `${request.method} ${new URL(request.url).pathname}`;
    const handler = table[key];
    if (!handler) {
      return toResponse({ status: 404, body: { error: "not_found", message: "Resource not found." } });
    }
    const reply = typeof handler === "function" ? await handler(request) : handler;
    return toResponse(reply);
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

/** Calls made to `METHOD /path`. */
export function callsTo(fetchMock: ReturnType<typeof mockApi>, method: string, path: string) {
  return fetchMock.mock.calls.filter(([input, init]) => {
    const url = new URL(String(input), "http://localhost");
    return (init?.method ?? "GET") === method && url.pathname === path;
  });
}
