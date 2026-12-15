import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError } from "../../lib/api.ts";
import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockHandler, type MockReply, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeCamera, uninstallFakeBrowser } from "../kiosk/testing/fakeBrowser.ts";
import { installFakeScanSocket } from "../kiosk-scan/testing/fakeScanSocket.ts";
import { ManualCheckInDrawer } from "./ManualCheckInDrawer.tsx";
import type { ManualCheckInSource } from "./manualCheckInSource.ts";
import { RECEIPT_HOLD_MS, RECEIPT_NOTICE_HOLD_MS } from "./ReceiptNotice.tsx";
import {
  checkedInFixture,
  duplicateFixture,
  FAKE_LRN,
  foundFixture,
  matchFixture,
} from "./testing/fixtures.ts";

const LOOKUP = "/api/kiosks/current/manual-check-in/lookup";
const RECORD = "/api/kiosks/current/manual-check-in";
const UNLOCK = "/api/kiosks/current/rail-unlock";

const NOT_FOUND: MockReply = {
  body: {
    status: "not_found",
    searched_type: null,
    message: "No matching Person found. Try again or register a walk-in Visitor.",
  },
};
const DUPLICATE: MockReply = {
  status: 409,
  body: {
    error: "duplicate_check_in",
    message: "Already recorded just now",
    recent_duplicate: duplicateFixture(),
  },
};

function stationApi(routes: MockRoutes, kiosk: Kiosk = kioskFixture()) {
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: true } },
    "GET /api/kiosks/current": { body: kiosk },
    [`POST ${LOOKUP}`]: { body: foundFixture() },
    [`POST ${RECORD}`]: { body: checkedInFixture() },
    [`POST ${UNLOCK}`]: { body: {} },
    ...routes,
  });
}

function bodiesOf(fetchMock: ReturnType<typeof mockApi>, path: string) {
  return callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));
}

/** Answers each call with the next reply, then repeats the last one. */
function inTurn(first: MockReply, ...rest: MockReply[]): MockHandler {
  let next = first;
  return () => {
    const reply = next;
    next = rest.shift() ?? reply;
    return reply;
  };
}

type User = ReturnType<typeof renderApp>["user"];

const searchField = () => screen.getByLabelText("ID, name, or QR code");
const drawer = () => screen.getByRole("dialog", { name: "Manual Check-In" });

async function openDrawer() {
  const { user } = renderApp("/kiosk");
  await user.click(await screen.findByRole("button", { name: "Manual Check-In" }));
  return user;
}

async function find(user: User, query: string) {
  await user.type(searchField(), `${query}{Enter}`);
}

async function pick(user: User, name = /Ana Santos/) {
  await user.click(await within(drawer()).findByRole("button", { name }));
}

describe("ManualCheckInDrawer on the Kiosk station", () => {
  beforeEach(() => {
    installFakeCamera();
    installFakeScanSocket();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it.each(["2026-00142", "Ana Santos", "STUDENT_NO:2026-00142", "PASS_NO:V-014"])(
    "fr_009 looks up %j and lists the Person with type and non-LRN identifiers",
    async (query) => {
      const fetchMock = stationApi({});
      const user = await openDrawer();
      expect(searchField()).toHaveFocus();
      await find(user, query);

      const row = await within(drawer()).findByRole("button", { name: /Ana Santos/ });
      expect(row).toHaveTextContent("Student · JHS");
      expect(row).toHaveTextContent("Student No. 2026-00142");
      expect(searchField()).toHaveAttribute("type", "text");
      expect(bodiesOf(fetchMock, LOOKUP)).toEqual([{ query }]);
    },
  );

  it("fr_009 tells the Guard about inactive and cut-off matches", async () => {
    stationApi({
      [`POST ${LOOKUP}`]: {
        body: foundFixture([matchFixture()], { truncated: true, inactive_matches: 2 }),
      },
    });
    const user = await openDrawer();
    await find(user, "Santos");

    expect(await screen.findByText(/2 more matches are not currently enrolled/)).toBeInTheDocument();
    expect(screen.getByText(/Type more of the name/)).toBeInTheDocument();
  });

  it.each([FAKE_LRN, `LRN:${FAKE_LRN}`])(
    "nfr_003 conceals a typed LRN (%j), clears it after the lookup, and never shows it",
    async (query) => {
      const fetchMock = stationApi({
        [`POST ${LOOKUP}`]: {
          body: foundFixture([
            matchFixture({
              identifiers: [
                { type: "LRN", value: FAKE_LRN },
                { type: "STUDENT_NO", value: FAKE_LRN },
                { type: "PASS_NO", value: "V-014" },
              ],
            }),
          ]),
        },
      });
      const user = await openDrawer();
      await user.type(searchField(), query);
      expect(searchField()).toHaveAttribute("type", "password");
      expect(screen.getByText("Hidden because this may be an LRN.")).toBeInTheDocument();
      await user.keyboard("{Enter}");

      await within(drawer()).findByRole("button", { name: /Ana Santos/ });
      expect(bodiesOf(fetchMock, LOOKUP)).toEqual([{ query }]);
      expect(searchField()).toHaveValue("");
      expect(drawer()).toHaveTextContent("Pass No. V-014");
      expect(document.documentElement.outerHTML).not.toContain(FAKE_LRN);

      await pick(user);
      expect(document.documentElement.outerHTML).not.toContain(FAKE_LRN);
    },
  );

  it("nfr_003 keeps the search hidden until the field is empty", async () => {
    stationApi({});
    const user = await openDrawer();
    await user.type(searchField(), `${FAKE_LRN}{Backspace>7/}`);
    expect(searchField()).toHaveValue("00000");
    expect(searchField()).toHaveAttribute("type", "password");

    await user.type(searchField(), "{Backspace>5/}Ana");
    expect(searchField()).toHaveAttribute("type", "text");
  });

  it("nfr_003 leaves an LRN out of not-found and error messages", async () => {
    stationApi({ [`POST ${LOOKUP}`]: inTurn({ status: 503 }, NOT_FOUND) });
    const user = await openDrawer();
    await find(user, FAKE_LRN);
    expect(await screen.findByRole("alert")).toHaveTextContent("That didn't work.");
    expect(document.body).not.toHaveTextContent(FAKE_LRN);

    await user.type(searchField(), "{Enter}");
    await screen.findByText(/No matching Person found/);
    expect(document.documentElement.outerHTML).not.toContain(FAKE_LRN);
  });

  it("fr_009 blocks an inactive Person with Not currently enrolled and names nobody", async () => {
    stationApi({
      [`POST ${LOOKUP}`]: {
        body: { status: "inactive", searched_type: null, message: "Not currently enrolled" },
      },
    });
    const user = await openDrawer();
    await find(user, "2026-00142");

    const block = await screen.findByRole("alert");
    expect(block).toHaveTextContent("Not currently enrolled");
    expect(block).toHaveClass("border-[#c0352b]");
    expect(screen.queryByRole("list", { name: "Matching people" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Record/ })).not.toBeInTheDocument();
  });

  it("fr_009 offers a retry, then a Walk-in Visitor handoff, when nobody matches", async () => {
    stationApi({ [`POST ${LOOKUP}`]: NOT_FOUND });
    const user = await openDrawer();
    await find(user, "Nobody Here");

    await user.click(await screen.findByRole("button", { name: "Try again" }));
    expect(searchField()).toHaveValue("");
    expect(searchField()).toHaveFocus();
    expect(screen.queryByText(/No matching Person found/)).not.toBeInTheDocument();

    await find(user, "Nobody Here");
    await user.click(await screen.findByRole("button", { name: "Register Walk-in Visitor" }));
    expect(screen.getByRole("dialog", { name: "Walk-in Visitor" })).toBeInTheDocument();
    expect(screen.queryByRole("dialog", { name: "Manual Check-In" })).not.toBeInTheDocument();
  });

  it("fr_009 warns about a duplicate found by the lookup and needs an explicit confirmation", async () => {
    const fetchMock = stationApi({
      [`POST ${LOOKUP}`]: {
        body: foundFixture([matchFixture({ recent_duplicate: duplicateFixture() })]),
      },
      [`POST ${RECORD}`]: { body: checkedInFixture({ outcome: "checked_out" }) },
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);

    const warning = screen.getByRole("alert");
    expect(warning).toHaveTextContent("Ana Santos was already checked in");
    expect(warning).toHaveTextContent("Recording again will check them out.");
    expect(warning).toHaveClass("border-[#a35b00]");
    const submit = screen.getByRole("button", { name: "Record check-out" });
    expect(submit).toBeDisabled();

    await user.click(screen.getByRole("checkbox", { name: "Record it anyway" }));
    await user.click(submit);
    expect(await within(drawer()).findByText(/Checked out at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, RECORD)).toEqual([
      { person_id: matchFixture().person_id, reason: "scan_fallback", confirm_duplicate: true },
    ]);
  });

  it("fr_009 warns when the server reports the duplicate on submit", async () => {
    const fetchMock = stationApi({
      [`POST ${RECORD}`]: inTurn(DUPLICATE, { body: checkedInFixture() }),
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("button", { name: "Record attendance" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("already checked in");
    expect(screen.getByRole("button", { name: "Record check-out" })).toBeDisabled();
    await user.click(screen.getByRole("checkbox", { name: "Record it anyway" }));
    await user.click(screen.getByRole("button", { name: "Record check-out" }));

    await waitFor(() => expect(bodiesOf(fetchMock, RECORD)).toHaveLength(2));
    const [first, second] = bodiesOf(fetchMock, RECORD);
    expect(first).not.toHaveProperty("confirm_duplicate");
    expect(second).toMatchObject({ confirm_duplicate: true });
  });

  it("fr_009 asks the server about duplicates again after a confirmed entry lost its answer", async () => {
    const fetchMock = stationApi({
      [`POST ${LOOKUP}`]: {
        body: foundFixture([matchFixture({ recent_duplicate: duplicateFixture() })]),
      },
      [`POST ${RECORD}`]: inTurn({ status: 502 }, DUPLICATE),
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("checkbox", { name: "Record it anyway" }));
    await user.click(screen.getByRole("button", { name: "Record check-out" }));
    await user.click(await screen.findByRole("button", { name: "Record attendance" }));

    expect(await screen.findByRole("checkbox", { name: "Record it anyway" })).not.toBeChecked();
    expect(bodiesOf(fetchMock, RECORD)[1]).not.toHaveProperty("confirm_duplicate");
  });

  it("fr_009 pre-selects Biometric opt-out without active consent and needs a note for Other", async () => {
    const fetchMock = stationApi({
      [`POST ${LOOKUP}`]: { body: foundFixture([matchFixture({ has_active_consent: false })]) },
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);

    const reasons = within(screen.getByRole("group", { name: "Reason" }));
    expect(reasons.getAllByRole("radio").map((radio) => radio.closest("label")?.textContent)).toEqual([
      "Biometric opt-out",
      "Scan fallback",
      "Offline capture",
      "Other...",
    ]);
    expect(reasons.getByRole("radio", { name: "Biometric opt-out" })).toBeChecked();

    await user.click(reasons.getByRole("radio", { name: "Other..." }));
    const submit = screen.getByRole("button", { name: "Record attendance" });
    expect(submit).toBeDisabled();
    await user.type(screen.getByLabelText(/What is the reason/), "   ");
    expect(submit).toBeDisabled();
    await user.type(screen.getByLabelText(/What is the reason/), "Bandaged face ");
    await user.click(submit);

    await waitFor(() =>
      expect(bodiesOf(fetchMock, RECORD)).toEqual([
        { person_id: matchFixture().person_id, reason: "other", note: "Bandaged face" },
      ]),
    );
  });

  it("fr_009 shows a refused entry, such as a Person archived since the lookup", async () => {
    stationApi({
      [`POST ${RECORD}`]: {
        status: 409,
        body: { error: "conflict", message: "Not currently enrolled" },
      },
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("button", { name: "Record attendance" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Not currently enrolled");
  });

  it("fr_006 fr_009 shows the confirmation and puts the entry on the 30-second Undo rail", async () => {
    const message = "The earlier check-in had no check-out.";
    stationApi({
      [`POST ${RECORD}`]: {
        body: checkedInFixture({ guard_notice: { notice: "missed_checkout_marked", message } }),
      },
    });
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("button", { name: "Record attendance" }));

    expect(await within(drawer()).findByText(/Checked in at/)).toBeInTheDocument();
    expect(within(drawer()).getByRole("note")).toHaveTextContent(message);
    const rail = screen.getByRole("complementary", { name: "Recent scans" });
    expect(within(rail).getByRole("listitem", { name: "Ana Santos, Check-in" })).toBeInTheDocument();
    expect(within(rail).getByRole("timer")).toHaveTextContent(/^(30|29|28)s$/);

    await user.click(screen.getByRole("button", { name: "Done" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(within(rail).getByRole("button", { name: /Undo check-in for Ana Santos/ })).toBeInTheDocument();
  });

  it("nfr_002 sends no credential on an Attended Kiosk", async () => {
    const fetchMock = stationApi({});
    const user = await openDrawer();
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("button", { name: "Record attendance" }));
    await screen.findByRole("button", { name: "Done" });

    expect(callsTo(fetchMock, "POST", UNLOCK)).toHaveLength(0);
    for (const body of [...bodiesOf(fetchMock, LOOKUP), ...bodiesOf(fetchMock, RECORD)]) {
      expect(body).not.toHaveProperty("pin");
      expect(body).not.toHaveProperty("password");
    }
  });

  it("nfr_002 asks for the PIN once on an Unattended Kiosk, keeps it in memory, and drops it on close", async () => {
    const pin = "482913";
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const fetchMock = stationApi({}, kioskFixture({ lock_mode: "unattended" }));
    const { user } = renderApp("/kiosk");
    const openLocked = async () =>
      user.click(await screen.findByRole("button", { name: "Manual Check-In, needs password or PIN" }));

    await openLocked();
    await user.type(screen.getByLabelText("6-digit PIN"), pin);
    await user.click(screen.getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(searchField()).toBeInTheDocument());
    await find(user, "Ana");
    await pick(user);
    await user.click(screen.getByRole("button", { name: "Record attendance" }));
    await user.click(await screen.findByRole("button", { name: "Done" }));

    expect(bodiesOf(fetchMock, UNLOCK)).toEqual([{ pin, action: "manual_check_in" }]);
    expect(bodiesOf(fetchMock, LOOKUP)).toEqual([{ query: "Ana", pin }]);
    expect(bodiesOf(fetchMock, RECORD)).toEqual([
      { person_id: matchFixture().person_id, reason: "scan_fallback", pin },
    ]);
    expect(JSON.stringify(setItem.mock.calls)).not.toContain(pin);
    expect(document.documentElement.outerHTML).not.toContain(pin);

    await openLocked();
    expect(screen.getByLabelText("6-digit PIN")).toHaveValue("");
    expect(screen.queryByLabelText("ID, name, or QR code")).not.toBeInTheDocument();
    expect(callsTo(fetchMock, "POST", LOOKUP)).toHaveLength(1);
  });
});

describe("ManualCheckInDrawer with its own source", () => {
  function renderDrawer(source: ManualCheckInSource) {
    const props = {
      mode: "auto" as const,
      credential: null,
      onRecorded: vi.fn(),
      onRegisterVisitor: vi.fn(),
      onClose: vi.fn(),
    };
    render(<ManualCheckInDrawer {...props} source={source} />);
    return props;
  }
  const typeAndFind = async (text: string) => {
    fireEvent.change(searchField(), { target: { value: text } });
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Find" })));
  };

  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("fr_009 lets an offline source refuse an LRN and queue a raw identifier without an Undo", async () => {
    const source: ManualCheckInSource = {
      searchHint: "Offline hint",
      search: vi.fn(async (query: string) => {
        if (query.startsWith("LRN:")) {
          throw new ApiError({ status: 0, code: "validation", message: "No LRN while offline." });
        }
        return { status: "unverified" as const, identifier: query };
      }),
      submit: vi.fn(async () => ({ kind: "queued" as const, identifier: "PASS_NO:V-014" })),
    };
    const props = renderDrawer(source);
    expect(screen.getByText("Offline hint")).toBeInTheDocument();

    await typeAndFind(`LRN:${FAKE_LRN}`);
    expect(screen.getByRole("alert")).toHaveTextContent("No LRN while offline.");

    await typeAndFind("PASS_NO:V-014");
    expect(screen.getByRole("radio", { name: "Offline capture" })).toBeChecked();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Record attendance" })));

    expect(source.submit).toHaveBeenCalledWith(
      {
        subject: { kind: "raw", identifier: "PASS_NO:V-014" },
        reason: "offline_capture",
        confirmDuplicate: false,
      },
      null,
    );
    expect(screen.getByRole("status")).toHaveTextContent("Saved on this Kiosk.");
    expect(props.onRecorded).not.toHaveBeenCalled();
  });

  it.each([
    { notice: null, hold: RECEIPT_HOLD_MS },
    { notice: { notice: "missed_checkout_marked", message: "Missed." }, hold: RECEIPT_NOTICE_HOLD_MS },
  ])("nfr_002 closes on its own $hold ms after the entry is saved", async ({ notice, hold }) => {
    const confirmation = checkedInFixture({ guard_notice: notice });
    const props = renderDrawer({
      searchHint: "",
      search: async () => foundFixture(),
      submit: async () => ({ kind: "recorded", confirmation }),
    });
    await typeAndFind("Ana");
    fireEvent.click(screen.getByRole("button", { name: /Ana Santos/ }));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Record attendance" })));
    expect(props.onRecorded).toHaveBeenCalledWith(confirmation, Date.now());

    act(() => void vi.advanceTimersByTime(hold - 1));
    expect(props.onClose).not.toHaveBeenCalled();
    act(() => void vi.advanceTimersByTime(1));
    expect(props.onClose).toHaveBeenCalledTimes(1);
  });
});
