import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockReply, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeCamera, uninstallFakeBrowser } from "../kiosk/testing/fakeBrowser.ts";
import { installFakeScanSocket } from "../kiosk-scan/testing/fakeScanSocket.ts";
import { duplicateFixture } from "../manual-checkin/testing/fixtures.ts";
import { NEW_VISITOR, VISIT, visitorCheckedInFixture, visitorFixture } from "./testing/fixtures.ts";
import { contactField, fillVisit, fillVisitor, searchField } from "./testing/visitorForm.ts";

const SEARCH = "/api/kiosks/current/visitors/search";
const REGISTER = "/api/kiosks/current/visitors/register";
const CHECK_IN = "/api/kiosks/current/visitors/check-in";
const UNLOCK = "/api/kiosks/current/rail-unlock";
const PERSON = visitorFixture().person_id;

const FOUND: MockReply = { body: { matches: [visitorFixture()], truncated: false } };
const NOBODY: MockReply = { body: { matches: [], truncated: false } };
const conflict = (error: string, message: string, extra: object = {}): MockReply => ({
  status: 409,
  body: { error, message, ...extra },
});
const DUPLICATE = conflict("duplicate_check_in", "Already recorded just now", {
  recent_duplicate: duplicateFixture(),
});

/** Answers each call with the next reply, then repeats the last one. */
function inTurn(first: MockReply, ...rest: MockReply[]) {
  let next = first;
  return () => {
    const reply = next;
    next = rest.shift() ?? reply;
    return reply;
  };
}

function stationApi(routes: MockRoutes = {}, kiosk: Kiosk = kioskFixture()) {
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: true } },
    "GET /api/kiosks/current": { body: kiosk },
    [`POST ${SEARCH}`]: FOUND,
    [`POST ${REGISTER}`]: { body: visitorCheckedInFixture() },
    [`POST ${CHECK_IN}`]: { body: visitorCheckedInFixture({ person_created: false }) },
    [`POST ${UNLOCK}`]: { body: {} },
    ...routes,
  });
}

function bodiesOf(fetchMock: ReturnType<typeof mockApi>, path: string) {
  return callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));
}

type User = ReturnType<typeof renderApp>["user"];
const drawer = () => screen.getByRole("dialog", { name: "Walk-in Visitor" });
const rail = () => screen.getByRole("complementary", { name: "Recent scans" });
const checkInButton = () => screen.getByRole("button", { name: "Check in" });

async function openDrawer() {
  const { user } = renderApp("/kiosk");
  await user.click(await screen.findByRole("button", { name: "Walk-in Visitor" }));
  return user;
}
const search = (user: User, query: string) => user.type(searchField(), `${query}{Enter}`);
async function pickReturning(user: User) {
  await search(user, "Reyes");
  await user.click(await screen.findByRole("button", { name: /Cara Reyes/ }));
}
async function openNewForm(user: User, query = "Cara Reyes") {
  await search(user, query);
  await user.click(await screen.findByRole("button", { name: /register new Visitor/i }));
}

describe("VisitorDrawer on the Kiosk station", () => {
  beforeEach(() => {
    installFakeCamera();
    installFakeScanSocket();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it("fr_012 needs a search answer before it offers a new Visitor", async () => {
    stationApi({ [`POST ${SEARCH}`]: inTurn({ status: 503 }, NOBODY) });
    const user = await openDrawer();
    const offer = () => screen.queryByRole("button", { name: /register new Visitor/i });
    expect(searchField()).toHaveFocus();
    expect(offer()).not.toBeInTheDocument();

    await search(user, "Cara");
    expect(await screen.findByRole("alert")).toHaveTextContent("That didn't work.");
    expect(offer()).not.toBeInTheDocument();

    await user.type(searchField(), "{Enter}");
    expect(await screen.findByText("No active Visitor matches.")).toBeInTheDocument();
    expect(offer()).toBeInTheDocument();

    // An answer to other text doesn't count.
    await user.type(searchField(), " Reyes");
    expect(offer()).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Given name")).not.toBeInTheDocument();
  });

  it("fr_012 fr_006 checks a returning Visitor in with fresh details and opens the 30-second Undo", async () => {
    const fetchMock = stationApi();
    const user = await openDrawer();
    await search(user, "09171234567");
    const row = await screen.findByRole("button", { name: /Cara Reyes/ });
    expect(row).toHaveTextContent("Contact ending in 4567");
    await user.click(row);

    expect(screen.queryByLabelText("Given name")).not.toBeInTheDocument();
    for (const label of ["Purpose of the visit", "Person or office to visit", "Pass No."]) {
      expect(screen.getByLabelText(label)).toHaveValue("");
    }
    // A scanner types the QR text and Enter.
    await fillVisit(user, "PASS_NO:V-014{Enter}");

    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, SEARCH)).toEqual([{ query: "09171234567" }]);
    expect(bodiesOf(fetchMock, CHECK_IN)).toEqual([{ person_id: PERSON, ...VISIT }]);
    expect(callsTo(fetchMock, "POST", REGISTER)).toHaveLength(0);
    expect(within(rail()).getByRole("listitem", { name: "Cara Reyes, Check-in" })).toBeInTheDocument();
    expect(within(rail()).getByRole("timer")).toHaveTextContent(/^(30|29|28)s$/);

    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("fr_012 fr_006 registers a new Visitor without biometrics and opens the 30-second Undo", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: NOBODY });
    const user = await openDrawer();
    await openNewForm(user, "0917 123 4567");
    // The searched number is already filled in.
    expect(contactField()).toHaveValue("0917 123 4567");
    await fillVisitor(user);
    await user.click(screen.getByRole("radio", { name: "Minor, under 18" }));
    await user.click(screen.getByRole("radio", { name: "Female" }));
    await fillVisit(user);
    await user.click(checkInButton());

    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    // Exactly these fields: no consent, photo, or embedding.
    expect(bodiesOf(fetchMock, REGISTER)).toEqual([
      { ...NEW_VISITOR, ...VISIT, is_minor: true, sex: "female" },
    ]);
    expect(within(rail()).getByRole("button", { name: /Undo check-in for Cara Reyes/ })).toBeInTheDocument();
  });

  it("fr_012 shows each missing field, moves to the first one, and sends nothing", async () => {
    const fetchMock = stationApi({ [`POST ${SEARCH}`]: NOBODY });
    const user = await openDrawer();
    await openNewForm(user);
    await user.type(contactField(), "12345");
    await user.click(checkInButton());

    expect(screen.getByText(/Enter the given name/)).toBeInTheDocument();
    expect(screen.getByText(/Enter a contact number with 7 to 15 digits/)).toBeInTheDocument();
    expect(screen.getByText("Pick adult or minor.")).toBeInTheDocument();
    expect(screen.getByText(/Enter the visit purpose/)).toBeInTheDocument();
    expect(screen.getByText(/Enter or scan the pass number/)).toBeInTheDocument();
    expect(screen.getByLabelText("Given name")).toHaveFocus();
    expect(callsTo(fetchMock, "POST", REGISTER)).toHaveLength(0);

    await user.type(screen.getByLabelText("Given name"), "C");
    expect(screen.queryByText(/Enter the given name/)).not.toBeInTheDocument();
  });

  it("fr_012 keeps the form when the pass is in use and takes another pass", async () => {
    const message = "This pass is on another open visit.";
    const fetchMock = stationApi({
      [`POST ${CHECK_IN}`]: inTurn(conflict("pass_no_in_use", message), { body: visitorCheckedInFixture() }),
    });
    const user = await openDrawer();
    await pickReturning(user);
    await fillVisit(user);
    await user.click(checkInButton());

    expect(await screen.findByText(message)).toBeInTheDocument();
    const pass = screen.getByLabelText("Pass No.");
    await waitFor(() => expect(pass).toHaveFocus());
    expect(pass).toHaveAccessibleDescription(message);
    await user.clear(pass);
    expect(screen.queryByText(message)).not.toBeInTheDocument();
    await user.type(pass, "V-015");
    await user.click(checkInButton());
    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN).map((body) => body.pass_no)).toEqual(["V-014", "V-015"]);
  });

  it("fr_012 reuses the profile when the new Visitor already exists", async () => {
    const other = visitorFixture({ person_id: "20000000-0000-4000-8000-000000000008", full_name: "Dan Reyes" });
    const fetchMock = stationApi({
      [`POST ${SEARCH}`]: inTurn(NOBODY, { body: { matches: [other, visitorFixture()], truncated: false } }),
      [`POST ${REGISTER}`]: conflict("visitor_exists", "A Visitor with this name already exists.", {
        person_id: PERSON,
      }),
    });
    const user = await openDrawer();
    await openNewForm(user);
    await fillVisitor(user);
    await fillVisit(user);
    await user.click(checkInButton());
    expect(await screen.findByRole("alert")).toHaveTextContent("already exists");

    await user.click(screen.getByRole("button", { name: "Use the existing Visitor" }));
    expect(await within(drawer()).findByText("Cara Reyes")).toBeInTheDocument();
    await user.click(checkInButton());
    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, SEARCH).at(-1)).toEqual({ query: "09171234567" });
    expect(bodiesOf(fetchMock, CHECK_IN)).toEqual([{ person_id: PERSON, ...VISIT }]);
    expect(callsTo(fetchMock, "POST", REGISTER)).toHaveLength(1);
  });

  it("fr_012 records a duplicate only after an explicit confirmation, asked again after a lost answer", async () => {
    const fetchMock = stationApi(
      { [`POST ${CHECK_IN}`]: inTurn(DUPLICATE, { status: 502 }, DUPLICATE, { body: visitorCheckedInFixture() }) },
      // A walk-in always checks in, also in Check-Out mode.
      kioskFixture({ mode: "check_out" }),
    );
    const user = await openDrawer();
    await pickReturning(user);
    await fillVisit(user);
    await user.click(checkInButton());

    const warning = await screen.findByRole("alert");
    expect(warning).toHaveTextContent("Cara Reyes was already checked in");
    expect(warning).toHaveTextContent("marks the first one as a missed check-out");
    const tick = () => screen.findByRole("checkbox", { name: "Record it anyway" });
    expect(checkInButton()).toBeDisabled();
    await user.click(await tick());
    await user.click(checkInButton());

    expect(await screen.findByText(/That didn't work/)).toBeInTheDocument();
    await user.click(checkInButton());
    expect(await tick()).not.toBeChecked();
    await user.click(await tick());
    await user.click(checkInButton());
    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, CHECK_IN).map((body) => body.confirm_duplicate)).toEqual([
      undefined,
      true,
      undefined,
      true,
    ]);
  });

  it("fr_012 says when a returning Visitor still has an open visit, and shows a refused search", async () => {
    stationApi({
      [`POST ${SEARCH}`]: inTurn(
        { status: 403, body: { error: "forbidden", message: "Not allowed." } },
        { body: { matches: [visitorFixture({ checked_in_since: "2026-12-08T01:00:00Z" })], truncated: true } },
      ),
    });
    const user = await openDrawer();
    await search(user, "Reyes");
    expect(await screen.findByRole("alert")).toHaveTextContent("This Operator can't register Visitors.");
    await user.type(searchField(), "{Enter}");
    expect(await screen.findByText(/Type more of the name/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Checked in since/ }));
    expect(screen.getByRole("note")).toHaveTextContent("missed check-out");
  });

  it("fr_012 opens the search from the Manual Check-In unknown-ID handoff", async () => {
    stationApi({
      "POST /api/kiosks/current/manual-check-in/lookup": {
        body: { status: "not_found", searched_type: null, message: "No matching Person found." },
      },
    });
    const { user } = renderApp("/kiosk");
    await user.click(await screen.findByRole("button", { name: "Manual Check-In" }));
    await user.type(screen.getByLabelText("ID, name, or QR code"), "V-999{Enter}");
    await user.click(await screen.findByRole("button", { name: "Register Walk-in Visitor" }));

    expect(drawer()).toBeInTheDocument();
    expect(searchField()).toHaveValue("");
    expect(screen.queryByLabelText("Given name")).not.toBeInTheDocument();
  });

  it("nfr_002 unlocks once on an Unattended Kiosk and sends the PIN with every Visitor call", async () => {
    const pin = "482913";
    const fetchMock = stationApi({}, kioskFixture({ lock_mode: "unattended" }));
    const { user } = renderApp("/kiosk");
    await user.click(await screen.findByRole("button", { name: "Walk-in Visitor, needs password or PIN" }));
    expect(screen.queryByLabelText("Visitor name or contact number")).not.toBeInTheDocument();
    await user.type(screen.getByLabelText("6-digit PIN"), pin);
    await user.click(screen.getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(searchField()).toBeInTheDocument());
    await pickReturning(user);
    await fillVisit(user);
    await user.click(checkInButton());
    await within(drawer()).findByText(/Checked in at/);

    expect(bodiesOf(fetchMock, UNLOCK)).toEqual([{ pin, action: "visitor_register" }]);
    expect(bodiesOf(fetchMock, SEARCH)).toEqual([{ query: "Reyes", pin }]);
    expect(bodiesOf(fetchMock, CHECK_IN)).toEqual([{ person_id: PERSON, ...VISIT, pin }]);
    expect(document.documentElement.outerHTML).not.toContain(pin);
  });
});
