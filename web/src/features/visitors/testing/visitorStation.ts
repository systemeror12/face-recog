import { screen } from "@testing-library/react";

import type { Kiosk } from "../../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../../test/fixtures.ts";
import { callsTo, mockApi, type MockReply, type MockRoutes } from "../../../test/mockApi.ts";
import { renderApp } from "../../../test/renderApp.tsx";
import { duplicateFixture } from "../../manual-checkin/testing/fixtures.ts";
import { visitorCheckedInFixture, visitorFixture } from "./fixtures.ts";
import { searchField } from "./visitorForm.ts";

export const SEARCH = "/api/kiosks/current/visitors/search";
export const REGISTER = "/api/kiosks/current/visitors/register";
export const CHECK_IN = "/api/kiosks/current/visitors/check-in";
export const UNLOCK = "/api/kiosks/current/rail-unlock";
export const PERSON = visitorFixture().person_id;

/** One returning `Visitor`, who may still opt in unless `active`. */
export const found = (active: boolean): MockReply => ({
  body: { matches: [visitorFixture({ has_active_biometrics: active })], truncated: false },
});
export const NOBODY: MockReply = { body: { matches: [], truncated: false } };
export const conflict = (error: string, message: string, extra: object = {}): MockReply => ({
  status: 409,
  body: { error, message, ...extra },
});
export const DUPLICATE = conflict("duplicate_check_in", "Already recorded just now", {
  recent_duplicate: duplicateFixture(),
});

/** Answers each call with the next reply, then repeats the last one. */
export function inTurn(first: MockReply, ...rest: MockReply[]) {
  let next = first;
  return () => {
    const reply = next;
    next = rest.shift() ?? reply;
    return reply;
  };
}

export function stationApi(routes: MockRoutes = {}, kiosk: Kiosk = kioskFixture()) {
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: true } },
    "GET /api/kiosks/current": { body: kiosk },
    [`POST ${SEARCH}`]: found(true),
    [`POST ${REGISTER}`]: { body: visitorCheckedInFixture() },
    [`POST ${CHECK_IN}`]: { body: visitorCheckedInFixture({ person_created: false }) },
    [`POST ${UNLOCK}`]: { body: {} },
    ...routes,
  });
}

export function bodiesOf(fetchMock: ReturnType<typeof mockApi>, path: string) {
  return callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));
}

export type User = ReturnType<typeof renderApp>["user"];
export const drawer = () => screen.getByRole("dialog", { name: "Walk-in Visitor" });
export const rail = () => screen.getByRole("complementary", { name: "Recent scans" });
export const checkInButton = () => screen.getByRole("button", { name: "Check in" });

export async function openDrawer() {
  const { user } = renderApp("/kiosk");
  await user.click(await screen.findByRole("button", { name: "Walk-in Visitor" }));
  return user;
}
export const search = (user: User, query: string) => user.type(searchField(), `${query}{Enter}`);
export async function pickReturning(user: User) {
  await search(user, "Reyes");
  await user.click(await screen.findByRole("button", { name: /Cara Reyes/ }));
}
export async function openNewForm(user: User, query = "Cara Reyes") {
  await search(user, query);
  await user.click(await screen.findByRole("button", { name: /register new Visitor/i }));
}
/** Leaves the consent step at its default "No". */
export async function checkInWithoutOptIn(user: User) {
  await user.click(screen.getByRole("button", { name: "Continue" }));
  await user.click(checkInButton());
}
