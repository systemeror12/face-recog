import { screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockHandler, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeEventSource } from "../live-dashboard/testing/fakeEventSource.ts";
import { snapshotFixture, syncExceptionEvent } from "../live-dashboard/testing/fixtures.ts";
import { FAKE_LRN, foundFixture, matchFixture } from "../manual-checkin/testing/fixtures.ts";
import { formatDateTime } from "./labels.ts";
import type { SyncException } from "./syncExceptionsApi.ts";
import {
  EXCEPTION_ID,
  exceptionFixture,
  listFixture,
  manualEntry,
  resolvedFixture,
  WALK_IN_ID,
  walkInException,
} from "./testing/fixtures.ts";

const LIST = "/api/sync-exceptions";
const LOOKUP = `${LIST}/people/lookup`;
const action = (name: string, id = EXCEPTION_ID) => `${LIST}/${id}/${name}`;
const BACK_GATE = kioskFixture({ id: "10000000-0000-4000-8000-000000000002", name: "Back Gate" });

let streams: ReturnType<typeof installFakeEventSource>;
/** What the server lists now. A test changes it, then sends the live event. */
let exceptions: SyncException[];

beforeEach(() => {
  streams = installFakeEventSource();
  exceptions = [exceptionFixture()];
});

function openAdmin(path: string, routes: MockRoutes = {}) {
  const fetchMock = mockApi({
    "GET /api/auth/me": { body: sessionFor("admin") },
    "GET /api/kiosks": { body: [kioskFixture(), BACK_GATE] },
    "GET /api/realtime/snapshot": () => ({
      body: snapshotFixture({ pending_sync_exceptions: exceptions.length }),
    }),
    [`GET ${LIST}`]: () => ({ body: listFixture(exceptions) }),
    ...routes,
  });
  return { fetchMock, ...renderApp(path) };
}

/** Opens the dedicated page and waits for the first card. */
async function openPage(routes: MockRoutes = {}) {
  const app = openAdmin("/sync-exceptions", routes);
  await cards();
  return app;
}

const cards = async () =>
  within(await screen.findByRole("list", { name: "Offline Sync Exceptions" })).findAllByRole("listitem");

const bodiesOf = (fetchMock: ReturnType<typeof mockApi>, path: string) =>
  callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));

const listQueries = (fetchMock: ReturnType<typeof mockApi>) =>
  callsTo(fetchMock, "GET", LIST).map(([input]) => new URL(String(input), "http://localhost").search);

/** Settles the exception on the fake server and answers with `resolvedFixture`. */
const settles =
  (status: "resolved" | "dismissed" = "resolved"): MockHandler =>
  () => {
    exceptions = [];
    return { body: resolvedFixture(status) };
  };

describe("Offline Sync Exceptions for an Admin", () => {
  it("fr_008 fr_010 updates the live dashboard badge and list when exceptions are parked and resolved", async () => {
    exceptions = [];
    const { user, fetchMock } = openAdmin("/live");
    await waitFor(() => expect(streams.all()).toHaveLength(1));
    const stream = streams.latest();
    stream.emit("ready", { sequence: 10 });
    const summary = within(await screen.findByRole("region", { name: "Offline Sync Exceptions" }));
    expect(summary.getByText("No Offline Sync Exceptions pending.")).toBeInTheDocument();
    await user.click(summary.getByRole("button", { name: "Review" }));
    expect(await summary.findByText("Nothing needs attention")).toBeInTheDocument();

    exceptions = [exceptionFixture(), walkInException()];
    stream.emit("sync_exception_parked", syncExceptionEvent(11, "sync_exception_parked", 2), 11);
    expect(await summary.findByText("2 Offline Sync Exceptions pending")).toBeInTheDocument();
    expect(await cards()).toHaveLength(2);

    exceptions = [walkInException()];
    stream.emit("sync_exception_resolved", syncExceptionEvent(12, "sync_exception_resolved", 1), 12);
    expect(await summary.findByText("1 Offline Sync Exception pending")).toBeInTheDocument();
    await waitFor(async () => expect(await cards()).toHaveLength(1));
    expect((await cards())[0]).toHaveTextContent("Walk-in Visitor at Main Gate");

    exceptions = [];
    stream.emit("sync_exception_resolved", syncExceptionEvent(13, "sync_exception_resolved", 0), 13);
    expect(await summary.findByText("No Offline Sync Exceptions pending.")).toBeInTheDocument();
    expect(await summary.findByText("Nothing needs attention")).toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", "/api/realtime/snapshot")).toHaveLength(1);

    await user.click(summary.getByRole("link", { name: "Open full page" }));
    expect(await screen.findByRole("heading", { name: "Offline Sync Exceptions", level: 1 })).toBeInTheDocument();
  });

  it("fr_008 reloads the list for an event that arrives while it is still loading", async () => {
    const replies: Array<(reply: { body: unknown }) => void> = [];
    openAdmin("/sync-exceptions", {
      [`GET ${LIST}`]: () => new Promise((resolve) => replies.push(resolve)),
    });
    await waitFor(() => expect(streams.all()).toHaveLength(1));
    streams.latest().emit("ready", { sequence: 10 });
    await waitFor(() => expect(replies).toHaveLength(2));
    streams.latest().emit("sync_exception_parked", syncExceptionEvent(11, "sync_exception_parked", 1), 11);
    await waitFor(() => expect(replies).toHaveLength(3));
    replies[2]?.({ body: listFixture([exceptionFixture()]) });
    expect(await cards()).toHaveLength(1);
  });

  it("fr_010 nfr_003 shows the Kiosk, reason, both times, and a safe summary, and filters", async () => {
    exceptions = [
      exceptionFixture({
        failure_code: "clock_skew",
        failure_message: "The Kiosk clock is more than 5 minutes off the server clock.",
        // The server masks these. Nothing may show even if it did not.
        entry: manualEntry({ identifier_value: FAKE_LRN, note: `ID ${FAKE_LRN}` }),
      }),
      walkInException({ kiosk_id: BACK_GATE.id, kiosk_name: BACK_GATE.name }),
    ];
    const { user, fetchMock } = await openPage();
    const [manual, walkIn] = await cards();
    expect(manual).toHaveTextContent("Manual Check-In at Main Gate");
    expect(manual).toHaveTextContent("Clock skew");
    expect(manual).toHaveTextContent("The Kiosk clock is more than 5 minutes off the server clock.");
    expect(manual).toHaveTextContent(`${formatDateTime("2026-12-08T00:10:00Z")} Kiosk clock`);
    expect(manual).toHaveTextContent(`${formatDateTime("2026-12-08T01:20:00Z")} server clock`);
    expect(manual).toHaveTextContent("Student No.********0001");
    expect(manual).toHaveTextContent("Check that the captured time is right.");
    expect(walkIn).toHaveTextContent("Walk-in Visitor at Back Gate");
    expect(walkIn).toHaveTextContent("Pass in use");
    expect(walkIn).toHaveTextContent("Cara Reyes");
    expect(walkIn).toHaveTextContent("Ends in 4567");
    expect(document.body).not.toHaveTextContent(FAKE_LRN);

    exceptions = [resolvedFixture("dismissed").exception];
    await user.click(screen.getByRole("button", { name: "Dismissed" }));
    await user.selectOptions(screen.getByRole("combobox", { name: "Kiosk" }), "Back Gate");
    await waitFor(() =>
      expect(listQueries(fetchMock)).toContain(`?status=dismissed&kiosk_id=${BACK_GATE.id}`),
    );
    const [settled] = await cards();
    expect(settled).toHaveTextContent("by Avery Admin");
    expect(settled).toHaveTextContent("ReasonTyped twice");
    expect(within(settled as HTMLElement).queryByRole("button")).not.toBeInTheDocument();
  });

  it("fr_010 offers only Dismiss for an entry captured at an impossible time", async () => {
    exceptions = [exceptionFixture({ queued_at: "1970-01-01T00:00:00Z", failure_code: "clock_skew" })];
    await openPage();
    const [card] = await cards();
    expect(card).toHaveTextContent("more than 7 days before it arrived, so it can only be dismissed");
    const buttons = within(card as HTMLElement).getAllByRole("button");
    expect(buttons.map((button) => button.textContent)).toEqual(["Dismiss"]);
  });

  it("fr_010 nfr_005 edits the identifier and retries, and keeps the form after a refusal", async () => {
    let refused = false;
    const { user, fetchMock } = await openPage({
      [`POST ${action("retry")}`]: () => {
        if (!refused) {
          refused = true;
          return {
            status: 409,
            body: {
              error: "entry_not_recorded",
              message: "No Person has this identifier.",
              failure_code: "person_not_found",
            },
          };
        }
        exceptions = [];
        return { body: resolvedFixture() };
      },
    });
    await user.click(screen.getByRole("button", { name: "Edit and retry" }));
    const dialog = within(screen.getByRole("dialog", { name: "Edit and retry" }));
    const id = dialog.getByLabelText("ID");
    expect(id).toHaveValue("2026-0O142");
    expect(id).toHaveFocus();

    await user.clear(id);
    await user.type(id, FAKE_LRN);
    expect(id).toHaveAttribute("type", "password");
    await user.click(dialog.getByRole("button", { name: "Retry entry" }));
    expect(dialog.getByRole("alert")).toHaveTextContent("An LRN can't be used here.");
    expect(callsTo(fetchMock, "POST", action("retry"))).toHaveLength(0);

    await user.clear(id);
    await user.type(id, "2026-00143");
    await user.click(dialog.getByRole("button", { name: "Retry entry" }));
    expect(await dialog.findByText("No Person has this identifier. The entry is still pending.")).toBeInTheDocument();

    await user.clear(id);
    await user.type(id, "2026-00142");
    await user.type(dialog.getByLabelText("Audit Log note (optional)"), "Letter O typed for zero");
    await user.click(dialog.getByRole("button", { name: "Retry entry" }));

    expect(await screen.findByText(/^Ana Santos checked in at/)).toBeInTheDocument();
    expect(screen.getByText("Recorded in the Audit Log.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await screen.findByText("Nothing needs attention")).toBeInTheDocument();
    expect(bodiesOf(fetchMock, action("retry"))).toEqual([
      { edit: { identifier_value: "2026-00143" } },
      { edit: { identifier_value: "2026-00142" }, note: "Letter O typed for zero" },
    ]);
  });

  it("fr_010 edits only the changed fields of a walk-in entry", async () => {
    exceptions = [walkInException()];
    const { user, fetchMock } = await openPage({ [`POST ${action("retry", WALK_IN_ID)}`]: settles() });
    await user.click(screen.getByRole("button", { name: "Edit and retry" }));
    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByLabelText("Contact number")).toHaveValue("");
    expect(dialog.getByText("Now ends in 4567. Leave blank to keep it.")).toBeInTheDocument();
    await user.clear(dialog.getByLabelText("Pass No."));
    await user.type(dialog.getByLabelText("Pass No."), "V-015");
    await user.click(dialog.getByRole("button", { name: "Retry entry" }));
    await waitFor(() =>
      expect(bodiesOf(fetchMock, action("retry", WALK_IN_ID))).toEqual([{ edit: { pass_no: "V-015" } }]),
    );
  });

  it("fr_010 nfr_003 matches an exception to an active Person found by a masked lookup", async () => {
    const { user, fetchMock } = await openPage({
      [`POST ${LOOKUP}`]: {
        body: foundFixture([
          matchFixture({
            identifiers: [
              { type: "STUDENT_NO", value: "2026-00142" },
              { type: "LRN", value: FAKE_LRN },
            ],
          }),
        ]),
      },
      [`POST ${action("match")}`]: settles(),
    });
    await user.click(screen.getByRole("button", { name: "Match to a Person" }));
    const dialog = within(screen.getByRole("dialog", { name: "Match to a Person" }));
    const search = dialog.getByLabelText("ID, name, or QR code");
    expect(search).toHaveFocus();
    await user.type(search, FAKE_LRN);
    expect(search).toHaveAttribute("type", "password");
    await user.keyboard("{Enter}");

    const person = await dialog.findByRole("button", { name: /Ana Santos/ });
    expect(person).toHaveTextContent("Student No. 2026-00142");
    expect(search).toHaveValue("");
    expect(document.body).not.toHaveTextContent(FAKE_LRN);
    await user.click(person);
    await user.type(dialog.getByLabelText("Audit Log note (optional)"), "Showed the school ID");
    await user.click(dialog.getByRole("button", { name: "Match and record" }));

    expect(await screen.findByText(/^Ana Santos checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, LOOKUP)).toEqual([{ query: FAKE_LRN }]);
    expect(bodiesOf(fetchMock, action("match"))).toEqual([
      { person_id: matchFixture().person_id, note: "Showed the school ID" },
    ]);
  });

  it("fr_010 blocks a match to someone who is not currently enrolled", async () => {
    const { user } = await openPage({
      [`POST ${LOOKUP}`]: {
        body: { status: "inactive", searched_type: "STUDENT_NO", message: "Not currently enrolled" },
      },
    });
    await user.click(screen.getByRole("button", { name: "Match to a Person" }));
    const dialog = within(screen.getByRole("dialog"));
    await user.type(dialog.getByLabelText("ID, name, or QR code"), "2026-00001{Enter}");
    expect(await dialog.findByRole("alert")).toHaveTextContent("Not currently enrolled");
    expect(dialog.queryByRole("button", { name: "Match and record" })).not.toBeInTheDocument();
  });

  it("fr_010 nfr_005 dismisses only with a reason that holds no LRN", async () => {
    const { user, fetchMock } = await openPage({ [`POST ${action("dismiss")}`]: settles("dismissed") });
    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    const dialog = within(screen.getByRole("dialog", { name: "Dismiss entry" }));
    const reason = dialog.getByLabelText("Reason");
    const confirm = dialog.getByRole("button", { name: "Dismiss entry" });

    await user.type(reason, "   ");
    await user.click(confirm);
    expect(dialog.getByRole("alert")).toHaveTextContent("Enter a reason.");
    expect(reason).toBeInvalid();

    await user.clear(reason);
    await user.type(reason, `Belongs to ${FAKE_LRN}`);
    await user.click(confirm);
    expect(dialog.getByRole("alert")).toHaveTextContent("Leave the LRN, or any 12-digit number, out");
    expect(callsTo(fetchMock, "POST", action("dismiss"))).toHaveLength(0);

    await user.clear(reason);
    await user.type(reason, " Typed twice ");
    await user.click(confirm);
    expect(await screen.findByText("Entry dismissed. No attendance was recorded.")).toBeInTheDocument();
    expect(await screen.findByText("Nothing needs attention")).toBeInTheDocument();
    expect(bodiesOf(fetchMock, action("dismiss"))).toEqual([{ reason: "Typed twice" }]);
  });

  it("fr_010 explains an exception someone else settled first and loads the list again", async () => {
    const { user } = await openPage({
      [`POST ${action("dismiss")}`]: () => {
        exceptions = [walkInException()];
        return {
          status: 409,
          body: {
            error: "already_resolved",
            message: "This exception was already resolved or dismissed.",
            status: "dismissed",
            resolved_at: "2026-12-08T02:00:00Z",
          },
        };
      },
    });
    await user.click(screen.getByRole("button", { name: "Dismiss" }));
    await user.type(screen.getByLabelText("Reason"), "Typed twice");
    await user.click(screen.getByRole("button", { name: "Dismiss entry" }));

    expect(await screen.findByText(/That entry was already dismissed at/)).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(async () => expect((await cards())[0]).toHaveTextContent("Walk-in Visitor"));
  });

  it.each([
    [422, "lrn_not_allowed", "An LRN can't be used here."],
    [403, "forbidden", "This Operator can't resolve this entry."],
    [404, "not_found", "That entry or Person is no longer on record."],
    [500, "internal", "That didn't work. Try again in a moment."],
  ])("fr_010 keeps the dialog open after HTTP %i %s", async (status, error, text) => {
    const { user } = await openPage({
      [`POST ${action("retry")}`]: { status, body: { error, message: "Refused." } },
    });
    await user.click(screen.getByRole("button", { name: "Edit and retry" }));
    await user.click(screen.getByRole("button", { name: "Retry entry" }));
    const dialog = within(screen.getByRole("dialog"));
    expect(await dialog.findByRole("alert")).toHaveTextContent(text);
    expect(dialog.getByRole("button", { name: "Retry entry" })).toBeEnabled();
  });

  it("nfr_002 refuses the campus-wide page to a Guard", async () => {
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: sessionFor("guard") },
      "GET /api/kiosks": { body: [] },
    });
    renderApp("/sync-exceptions");
    expect(await screen.findByText(/Only Admins can open this page/)).toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", LIST)).toHaveLength(0);
  });
});
