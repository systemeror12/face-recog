import { vi } from "vitest";

/** Fictional cameras. No real devices. */
export const FAKE_CAMERAS = [
  { deviceId: "camera-entrance", label: "Entrance Camera" },
  { deviceId: "camera-spare", label: "Spare Camera" },
] as const;

class FakeTrack extends EventTarget {
  readonly kind = "video";
  readyState: "live" | "ended" = "live";
  readonly deviceId: string;
  readonly stop = vi.fn(() => {
    this.readyState = "ended";
  });

  constructor(deviceId: string) {
    super();
    this.deviceId = deviceId;
  }

  getSettings() {
    return { deviceId: this.deviceId };
  }
}

/**
 * Installs a fake `navigator.mediaDevices`. Set `deny` to make
 * `getUserMedia` reject like a blocked permission, and call `disconnect`
 * to end the live track like an unplugged camera.
 */
export function installFakeCamera(options: { deny?: boolean } = {}) {
  const state = { deny: options.deny ?? false };
  const tracks: FakeTrack[] = [];

  const getUserMedia = vi.fn(async (constraints?: MediaStreamConstraints) => {
    if (state.deny) {
      throw new DOMException("Permission denied", "NotAllowedError");
    }
    const video = constraints?.video;
    const exact =
      typeof video === "object" && video.deviceId && typeof video.deviceId === "object"
        ? (video.deviceId as ConstrainDOMStringParameters).exact
        : undefined;
    const track = new FakeTrack(typeof exact === "string" ? exact : FAKE_CAMERAS[0].deviceId);
    tracks.push(track);
    return {
      getTracks: () => [track],
      getVideoTracks: () => [track],
    } as unknown as MediaStream;
  });

  const enumerateDevices = vi.fn(async () =>
    FAKE_CAMERAS.map((camera) => ({ kind: "videoinput", groupId: "", ...camera })),
  );

  const mediaDevices = Object.assign(new EventTarget(), { getUserMedia, enumerateDevices });
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: mediaDevices });

  return {
    state,
    getUserMedia,
    /** The `deviceId` asked for in the last `getUserMedia` call, if any. */
    lastRequestedDeviceId(): string | undefined {
      const constraints = getUserMedia.mock.calls.at(-1)?.[0];
      const video = constraints?.video;
      if (typeof video === "object" && video.deviceId && typeof video.deviceId === "object") {
        return (video.deviceId as ConstrainDOMStringParameters).exact as string | undefined;
      }
      return undefined;
    },
    disconnect() {
      const track = tracks.at(-1);
      if (track) {
        track.readyState = "ended";
        track.dispatchEvent(new Event("ended"));
      }
    },
  };
}

/** Installs a fake Fullscreen API on `document`. */
export function installFakeFullscreen() {
  let element: Element | null = null;
  const change = () => document.dispatchEvent(new Event("fullscreenchange"));

  Object.defineProperty(document, "fullscreenElement", {
    configurable: true,
    get: () => element,
  });
  const request = vi.fn(async () => {
    element = document.documentElement;
    change();
  });
  const exit = vi.fn(async () => {
    element = null;
    change();
  });
  Object.defineProperty(document.documentElement, "requestFullscreen", {
    configurable: true,
    value: request,
  });
  Object.defineProperty(document, "exitFullscreen", { configurable: true, value: exit });

  return {
    request,
    exit,
    /** The browser left fullscreen on its own, for example on Esc. */
    userLeaves() {
      element = null;
      change();
    },
    enter() {
      element = document.documentElement;
      change();
    },
  };
}

/** Removes the fakes and clears per-tab storage between tests. */
export function uninstallFakeBrowser() {
  Reflect.deleteProperty(navigator, "mediaDevices");
  Reflect.deleteProperty(document, "fullscreenElement");
  Reflect.deleteProperty(document, "exitFullscreen");
  Reflect.deleteProperty(document.documentElement, "requestFullscreen");
  window.sessionStorage.clear();
}
