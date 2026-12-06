import { useCallback, useEffect, useState } from "react";

/**
 * Why the camera is not live (FR-001). `disconnected` means a live track
 * ended, for example an unplugged USB camera.
 */
export type CameraErrorKind =
  | "denied"
  | "not_found"
  | "in_use"
  | "disconnected"
  | "unsupported"
  | "unknown";

export type CameraStatus = "starting" | "live" | "error";

export interface CameraDevice {
  deviceId: string;
  label: string;
}

export interface CameraController {
  status: CameraStatus;
  stream: MediaStream | null;
  error: CameraErrorKind | null;
  /** The camera in use, or the one asked for while starting or failed. */
  deviceId: string | null;
  devices: CameraDevice[];
  /** Switches to another camera (`null` for the browser default) and starts it. */
  select(deviceId: string | null): void;
  /** Asks the browser for the same camera again. */
  retry(): void;
}

type CameraResult =
  | { key: string; stream: MediaStream; deviceId: string | null }
  | { key: string; error: CameraErrorKind };

/** Maps a `getUserMedia` rejection to a {@link CameraErrorKind}. */
export function cameraErrorKind(error: unknown): CameraErrorKind {
  const name = error instanceof Error || error instanceof DOMException ? error.name : "";
  switch (name) {
    case "NotAllowedError":
    case "SecurityError":
    case "PermissionDeniedError":
      return "denied";
    case "NotFoundError":
    case "OverconstrainedError":
    case "DevicesNotFoundError":
      return "not_found";
    case "NotReadableError":
    case "AbortError":
    case "TrackStartError":
      return "in_use";
    default:
      return "unknown";
  }
}

async function listCameras(media: MediaDevices): Promise<CameraDevice[]> {
  try {
    const all = await media.enumerateDevices();
    return all
      .filter((device) => device.kind === "videoinput" && device.deviceId !== "")
      .map((device, index) => ({
        deviceId: device.deviceId,
        label: device.label || `Camera ${index + 1}`,
      }));
  } catch {
    return [];
  }
}

function stopStream(stream: MediaStream) {
  for (const track of stream.getTracks()) {
    track.stop();
  }
}

/**
 * Opens a camera with `getUserMedia` and keeps it honest: a denial, a
 * missing device, or a track that ends (disconnect) becomes an explicit
 * error instead of a frozen preview. Stops the stream on unmount or switch.
 */
export function useCamera(initialDeviceId: string | null): CameraController {
  const [requested, setRequested] = useState({ deviceId: initialDeviceId, attempt: 0 });
  const [result, setResult] = useState<CameraResult | null>(null);
  const [devices, setDevices] = useState<CameraDevice[]>([]);
  const requestKey = `${requested.deviceId ?? ""}#${requested.attempt}`;
  const requestedDeviceId = requested.deviceId;

  useEffect(() => {
    const media: MediaDevices | undefined = navigator.mediaDevices;
    let cancelled = false;
    let stream: MediaStream | null = null;

    if (typeof media?.getUserMedia !== "function") {
      void Promise.resolve().then(() => {
        if (!cancelled) {
          setResult({ key: requestKey, error: "unsupported" });
        }
      });
      return () => {
        cancelled = true;
      };
    }

    const refreshDevices = () => {
      void listCameras(media).then((list) => {
        if (!cancelled) {
          setDevices(list);
        }
      });
    };
    const onEnded = () => {
      if (!cancelled) {
        setResult({ key: requestKey, error: "disconnected" });
      }
    };

    media
      .getUserMedia({
        audio: false,
        video: requestedDeviceId ? { deviceId: { exact: requestedDeviceId } } : true,
      })
      .then(
        (opened) => {
          if (cancelled) {
            stopStream(opened);
            return;
          }
          stream = opened;
          const tracks = opened.getVideoTracks();
          for (const track of tracks) {
            track.addEventListener("ended", onEnded);
          }
          const actual = tracks[0]?.getSettings?.().deviceId;
          setResult({ key: requestKey, stream: opened, deviceId: actual || requestedDeviceId });
        },
        (error: unknown) => {
          if (!cancelled) {
            setResult({ key: requestKey, error: cameraErrorKind(error) });
          }
        },
      )
      .finally(refreshDevices);

    media.addEventListener?.("devicechange", refreshDevices);
    return () => {
      cancelled = true;
      media.removeEventListener?.("devicechange", refreshDevices);
      if (stream) {
        for (const track of stream.getVideoTracks()) {
          track.removeEventListener("ended", onEnded);
        }
        stopStream(stream);
      }
    };
  }, [requestKey, requestedDeviceId]);

  const select = useCallback((deviceId: string | null) => {
    setRequested((current) => ({ deviceId, attempt: current.attempt + 1 }));
  }, []);
  const retry = useCallback(() => {
    setRequested((current) => ({ ...current, attempt: current.attempt + 1 }));
  }, []);

  const current = result?.key === requestKey ? result : null;
  const base = { devices, select, retry };
  if (current === null) {
    return { ...base, status: "starting", stream: null, error: null, deviceId: requestedDeviceId };
  }
  if ("error" in current) {
    return { ...base, status: "error", stream: null, error: current.error, deviceId: requestedDeviceId };
  }
  return { ...base, status: "live", stream: current.stream, error: null, deviceId: current.deviceId };
}
