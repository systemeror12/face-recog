import { afterEach, describe, expect, it, vi } from "vitest";

import { readCameraDeviceId, saveCameraDeviceId } from "./cameraStorage.ts";

describe("cameraStorage", () => {
  afterEach(() => {
    window.sessionStorage.clear();
  });

  it("nfr_004 keeps only the opaque camera device ID in session storage", () => {
    saveCameraDeviceId("opaque-device-id");

    expect(readCameraDeviceId()).toBe("opaque-device-id");
    expect(Object.keys(window.sessionStorage)).toEqual(["facerecog.kiosk.cameraDeviceId"]);
    expect(window.localStorage.length).toBe(0);

    saveCameraDeviceId(null);
    expect(readCameraDeviceId()).toBeNull();
    expect(window.sessionStorage.length).toBe(0);
  });

  it("nfr_004 falls back to the default camera when storage is blocked", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new DOMException("Blocked", "SecurityError");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("Blocked", "SecurityError");
    });

    expect(() => saveCameraDeviceId("opaque-device-id")).not.toThrow();
    expect(readCameraDeviceId()).toBeNull();
  });
});
