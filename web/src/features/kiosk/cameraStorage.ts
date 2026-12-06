/**
 * Remembers which camera the launcher picked, for the station after the
 * route change (FR-001). Stores only the browser's opaque `deviceId` in
 * `sessionStorage`: no names, `LRN`s, photos, or embeddings (NFR-004).
 */
const STORAGE_KEY = "facerecog.kiosk.cameraDeviceId";

export function readCameraDeviceId(): string | null {
  try {
    const value = window.sessionStorage.getItem(STORAGE_KEY);
    return value === null || value === "" ? null : value;
  } catch {
    return null;
  }
}

export function saveCameraDeviceId(deviceId: string | null): void {
  try {
    if (deviceId === null || deviceId === "") {
      window.sessionStorage.removeItem(STORAGE_KEY);
    } else {
      window.sessionStorage.setItem(STORAGE_KEY, deviceId);
    }
  } catch {
    // Storage blocked: the station falls back to the default camera.
  }
}
