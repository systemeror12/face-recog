import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { complianceFixture } from "./testFixtures.ts";

const PATH = "/api/settings/compliance/do003";

function signedInAsAdmin(routes: Parameters<typeof mockApi>[0] = {}) {
  return mockApi({
    "GET /api/auth/me": { body: sessionFor("admin") },
    "GET /api/kiosks": { body: [] },
    [`GET ${PATH}`]: { body: complianceFixture(2) },
    ...routes,
  });
}

function topBar() {
  return screen.getByText("DO 003 checklist", { selector: "p" }).parentElement as HTMLElement;
}

describe("ComplianceChecklistPage", () => {
  it("fr_002_nfr_005 completes the DO 003 checklist with a reason and lists each change", async () => {
    const fetchMock = signedInAsAdmin({ [`PATCH ${PATH}`]: { body: complianceFixture(4) } });
    const { user } = renderApp("/compliance");

    expect(await screen.findByText("Kiosk launches are blocked.")).toBeInTheDocument();
    expect(screen.getByText("2 items still need an attestation.")).toBeInTheDocument();
    expect(screen.getAllByText("Not attested")).toHaveLength(2);
    expect(screen.getByRole("switch", { name: /Block Kiosk launches/ })).toBeChecked();

    const notice = "RA 10173 privacy notice and non-biometric opt-out active";
    await user.click(screen.getByRole("switch", { name: notice }));
    fireEvent.change(screen.getByLabelText("Date", { selector: "#do003-privacy_notice_opt_out_active-date" }), {
      target: { value: "2026-11-21" },
    });
    await user.type(
      screen.getByLabelText("Reference", { selector: "#do003-privacy_notice_opt_out_active-reference" }),
      "Notice posted at entrances",
    );

    await user.click(screen.getByRole("switch", { name: "Human oversight attested" }));
    fireEvent.change(screen.getByLabelText("Date", { selector: "#do003-human_oversight_attested-date" }), {
      target: { value: "2026-11-22" },
    });
    expect(screen.getByText(/Enter a reference/)).toBeInTheDocument();
    expect(within(topBar()).getByRole("button", { name: "Save changes" })).toBeDisabled();
    await user.type(
      screen.getByLabelText("Reference", { selector: "#do003-human_oversight_attested-reference" }),
      "Signed by school head",
    );

    expect(within(topBar()).getByText("2 unsaved changes")).toBeInTheDocument();
    await user.click(within(topBar()).getByRole("button", { name: "Save changes" }));
    const dialog = screen.getByRole("dialog", { name: "Save the checklist" });
    const changes = within(dialog).getByRole("list", { name: "Changes" });
    expect(changes).toHaveTextContent(notice);
    expect(changes).toHaveTextContent("Attested 2026-11-21, Notice posted at entrances");
    expect(changes).toHaveTextContent("Human oversight attested");

    await user.click(within(dialog).getByRole("button", { name: "Save changes" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("Enter a reason");
    expect(callsTo(fetchMock, "PATCH", PATH)).toHaveLength(0);

    await user.type(within(dialog).getByLabelText("Reason"), "Checklist signed off by the school head");
    await user.click(within(dialog).getByRole("button", { name: "Save changes" }));

    expect(await screen.findByText("Recorded in the Audit Log.")).toBeInTheDocument();
    expect(screen.getByText("Kiosks can launch.")).toBeInTheDocument();
    expect(screen.queryByText("Not attested")).not.toBeInTheDocument();
    const [call] = callsTo(fetchMock, "PATCH", PATH);
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({
      items: {
        privacy_notice_opt_out_active: { date: "2026-11-21", reference: "Notice posted at entrances" },
        human_oversight_attested: { date: "2026-11-22", reference: "Signed by school head" },
      },
      reason: "Checklist signed off by the school head",
    });
  });

  it("fr_002_nfr_005 turns the gate off and clears an attestation in one audited save", async () => {
    const fetchMock = signedInAsAdmin({ [`PATCH ${PATH}`]: { body: complianceFixture(1, false) } });
    const { user } = renderApp("/compliance");

    await user.click(await screen.findByRole("switch", { name: /Block Kiosk launches/ }));
    await user.click(screen.getByRole("switch", { name: "DepEd AI Registry logged" }));
    expect(screen.getByText("Saved value: On")).toBeInTheDocument();

    await user.click(within(topBar()).getByRole("button", { name: "Save changes" }));
    const changes = within(screen.getByRole("dialog")).getByRole("list", { name: "Changes" });
    expect(changes).toHaveTextContent("Enforce the DO 003 Compliance Gate");
    expect(changes).toHaveTextContent("Attested 2026-11-18, REF-2");
    expect(changes).toHaveTextContent("Not attested");
    await user.type(screen.getByLabelText("Reason"), "CHED campus, gate not required");
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Save changes" }));
    await screen.findByText("Recorded in the Audit Log.");

    const [call] = callsTo(fetchMock, "PATCH", PATH);
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({
      gate_enforced: false,
      items: { ai_registry_logged: null },
      reason: "CHED campus, gate not required",
    });
  });

  it("fr_002 rejects a future attestation date before saving", async () => {
    signedInAsAdmin();
    const { user } = renderApp("/compliance");

    await user.click(await screen.findByRole("switch", { name: "Human oversight attested" }));
    fireEvent.change(screen.getByLabelText("Date", { selector: "#do003-human_oversight_attested-date" }), {
      target: { value: "2999-01-01" },
    });
    expect(screen.getByText("The attestation date can't be in the future.")).toBeInTheDocument();
    expect(within(topBar()).getByRole("button", { name: "Save changes" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Reset Human oversight attested" }));
    expect(within(topBar()).queryByText(/unsaved change/)).not.toBeInTheDocument();
  });
});
