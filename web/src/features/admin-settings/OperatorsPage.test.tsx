import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { operatorFixture } from "./testFixtures.ts";
import type { OperatorListItem } from "./operatorsApi.ts";

const LOCKED_ID = "20000000-0000-4000-8000-000000000002";

function lockedOperator(): OperatorListItem {
  return operatorFixture({
    id: LOCKED_ID,
    username: "guard.three",
    display_name: "Lane Locked",
    lockout_tier: 2,
    locked_until: "2099-01-01T00:00:00Z",
    retry_after_secs: 110,
  });
}

describe("OperatorsPage", () => {
  it("nfr_001_nfr_005 unlocks a locked-out Operator with a reason and a live countdown", async () => {
    let unlocked = false;
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: sessionFor("admin") },
      "GET /api/kiosks": { body: [] },
      "GET /api/admin/operators": () => ({
        body: [
          operatorFixture(),
          unlocked ? { ...lockedOperator(), retry_after_secs: null, locked_until: null } : lockedOperator(),
        ],
      }),
      [`POST /api/admin/operators/${LOCKED_ID}/unlock`]: () => {
        unlocked = true;
        return { body: { operator_id: LOCKED_ID, lockout: { failed_login_attempts: 0 } } };
      },
    });
    const { user } = renderApp("/operators");

    const lockedCard = await screen.findByRole("region", { name: "Locked out" });
    expect(within(lockedCard).getByText("Lane Locked")).toBeInTheDocument();
    expect(within(lockedCard).getByText("Locked, 1:50 left")).toBeInTheDocument();
    expect(within(lockedCard).queryByText("Gray Guard")).not.toBeInTheDocument();

    await user.click(within(lockedCard).getByRole("button", { name: "Unlock Lane Locked" }));
    const dialog = screen.getByRole("dialog", { name: "Unlock Lane Locked" });
    expect(within(dialog).getByRole("list", { name: "Changes" })).toHaveTextContent("Locked out");

    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("Enter a reason");
    expect(callsTo(fetchMock, "POST", `/api/admin/operators/${LOCKED_ID}/unlock`)).toHaveLength(0);

    await user.type(within(dialog).getByLabelText("Reason"), "Verified identity at the front office");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));

    expect(await screen.findByText("Lane Locked can sign in again.")).toBeInTheDocument();
    expect(screen.getByText("Recorded in the Audit Log.")).toBeInTheDocument();
    expect(await within(lockedCard).findByText("Nobody is locked out right now.")).toBeInTheDocument();
    const [call] = callsTo(fetchMock, "POST", `/api/admin/operators/${LOCKED_ID}/unlock`);
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({ reason: "Verified identity at the front office" });
  });

  it("nfr_002_nfr_005 changes one permission switch only after a reason", async () => {
    const guard = operatorFixture({ overrides: { "reports.export": true } });
    const admin = operatorFixture({
      id: "20000000-0000-4000-8000-000000000009",
      username: "admin.two",
      display_name: "Ash Admin",
      role_preset: "admin",
    });
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: sessionFor("admin") },
      "GET /api/kiosks": { body: [] },
      "GET /api/admin/operators": { body: [admin, guard] },
      [`PUT /api/admin/operators/${guard.id}/permissions`]: {
        body: { operator_id: guard.id, role_preset: "guard", overrides: {}, permissions: [] },
      },
    });
    const { user } = renderApp("/operators");

    const switches = await screen.findByRole("group", { name: "Permissions for Gray Guard" });
    expect(screen.getByText("Admins hold every permission. Switches don't apply.")).toBeInTheDocument();
    const manual = within(switches).getByRole("switch", { name: "Manual Check-In" });
    expect(manual).toBeChecked();
    expect(within(switches).queryByRole("switch", { name: "Manage Operators" })).not.toBeInTheDocument();

    await user.click(manual);
    const dialog = screen.getByRole("dialog", { name: "Change this permission" });
    expect(within(dialog).getByRole("list", { name: "Changes" })).toHaveTextContent(
      "Manual Check-In for Gray Guard",
    );
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(manual).toBeChecked();
    expect(callsTo(fetchMock, "PUT", `/api/admin/operators/${guard.id}/permissions`)).toHaveLength(0);

    await user.click(manual);
    await user.type(screen.getByLabelText("Reason"), "Front desk handles manual check-ins now");
    await user.click(screen.getByRole("button", { name: "Change permission" }));

    expect(await screen.findByText("Manual Check-In turned off for Gray Guard.")).toBeInTheDocument();
    const [call] = callsTo(fetchMock, "PUT", `/api/admin/operators/${guard.id}/permissions`);
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({
      permissions: { "reports.export": true, "kiosk.manual_check_in": false },
      reason: "Front desk handles manual check-ins now",
    });
  });
});
