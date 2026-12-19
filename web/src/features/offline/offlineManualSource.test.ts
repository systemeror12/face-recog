import { describe, expect, it, vi } from "vitest";

import { FAKE_LRN, matchFixture } from "../manual-checkin/testing/fixtures.ts";
import { createOfflineManualSource } from "./offlineManualSource.ts";

function offlineSource() {
  const enqueue = vi.fn(async () => undefined);
  const source = createOfflineManualSource({
    kioskId: "10000000-0000-4000-8000-000000000001",
    mode: "check_out",
    plainType: "EMPLOYEE_NO",
    enqueue,
  });
  return { enqueue, source };
}

const raw = (identifier: string) => ({ kind: "raw" as const, identifier });

describe("offlineManualSource", () => {
  it.each([
    ["E-0042", "EMPLOYEE_NO:E-0042"],
    ["  1234567 ", "EMPLOYEE_NO:1234567"],
    ["STUDENT_NO:2026-00142", "STUDENT_NO:2026-00142"],
    [" pass_no : V-014\r\n", "PASS_NO:V-014"],
  ])("fr_010 accepts %j as an unchecked identifier", async (query, identifier) => {
    const { source } = offlineSource();
    expect(await source.search(query, null)).toEqual({ status: "unverified", identifier });
  });

  it.each([
    `LRN:${FAKE_LRN}`,
    FAKE_LRN,
    "0000-0000-0001",
    "0000 0000 0001",
    " lrn : 1",
    "LRN:",
    "LRN 1234",
    `STUDENT_NO:${FAKE_LRN}`,
    "STUDENT_NO:LRN:ABC",
  ])("nfr_004 refuses the LRN %j and never repeats it", async (query) => {
    const { source, enqueue } = offlineSource();
    await expect(source.search(query, null)).rejects.toMatchObject({
      code: "validation",
      message: "An LRN can't be saved offline. Use a student, employee, or pass number, or a QR code.",
    });
    await expect(
      source.submit({ subject: raw(query), reason: "offline_capture", confirmDuplicate: false }, null),
    ).rejects.toMatchObject({ code: "validation" });
    expect(enqueue).not.toHaveBeenCalled();
  });

  it.each([
    ["", /Type an ID/],
    ["   ", /Type an ID/],
    ["9".repeat(3).padEnd(201, "x"), /too long/],
    ["V-\u0000014", /can't be used/],
    ["Ana Santos", /Names can't be used offline/],
    ["BADGE:7", /QR code can't be used/],
    ["PASS_NO: ", /QR code can't be used/],
  ])("fr_010 nfr_004 refuses %j", async (query, message) => {
    const { source } = offlineSource();
    await expect(source.search(query, null)).rejects.toMatchObject({
      code: "validation",
      message: expect.stringMatching(message),
    });
  });

  it("fr_010 nfr_004 queues only the raw entry with its type, mode, and reason", async () => {
    const { source, enqueue } = offlineSource();
    const receipt = await source.submit(
      { subject: raw("PASS_NO:V-014"), reason: "other", note: "Bandaged face", confirmDuplicate: false },
      { pin: "482913" },
    );
    expect(receipt).toEqual({ kind: "queued", identifier: "PASS_NO:V-014" });
    expect(enqueue.mock.calls).toEqual([
      [
        {
          kind: "manual_check_in",
          kiosk_id: "10000000-0000-4000-8000-000000000001",
          mode: "check_out",
          identifier_type: "PASS_NO",
          identifier_value: "V-014",
          reason: "other",
          note: "Bandaged face",
        },
      ],
    ]);
  });

  it("nfr_004 refuses an LRN in the note and a looked-up Person", async () => {
    const { source, enqueue } = offlineSource();
    for (const note of [`Her number is ${FAKE_LRN}`, "has LRN # 12"]) {
      await expect(
        source.submit({ subject: raw("PASS_NO:V-014"), reason: "other", note, confirmDuplicate: false }, null),
      ).rejects.toMatchObject({ code: "validation", message: "Leave the LRN out of the reason." });
    }
    await expect(
      source.submit(
        { subject: { kind: "person", person: matchFixture() }, reason: "offline_capture", confirmDuplicate: false },
        null,
      ),
    ).rejects.toThrow("raw identifier only");
    expect(enqueue).not.toHaveBeenCalled();
  });

  it("fr_010 tells the Guard when the browser could not save the entry", async () => {
    const { source, enqueue } = offlineSource();
    enqueue.mockRejectedValueOnce(new Error("disk full"));
    await expect(
      source.submit({ subject: raw("PASS_NO:V-014"), reason: "offline_capture", confirmDuplicate: false }, null),
    ).rejects.toMatchObject({ code: "conflict", message: expect.stringContaining("Write it down") });
  });
});
