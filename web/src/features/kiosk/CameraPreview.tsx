import { useEffect, useRef } from "react";

export interface CameraPreviewProps {
  stream: MediaStream;
  label: string;
  className?: string;
  /** Receives the `<video>` while it is mounted, for frame capture (`T28`). */
  onVideoElement?(video: HTMLVideoElement | null): void;
}

/**
 * Live, muted, mirrored camera preview. Nothing here records or stores a
 * snapshot (NFR-004). The scanning view reads frames from the `<video>`
 * through `onVideoElement` and sends them only to the scan socket.
 */
export function CameraPreview({
  stream,
  label,
  className = "",
  onVideoElement,
}: CameraPreviewProps) {
  const videoRef = useRef<HTMLVideoElement>(null);

  useEffect(() => {
    const video = videoRef.current;
    if (!video) {
      return;
    }
    video.srcObject = stream;
    return () => {
      video.srcObject = null;
    };
  }, [stream]);

  useEffect(() => {
    if (!onVideoElement) {
      return;
    }
    onVideoElement(videoRef.current);
    return () => onVideoElement(null);
  }, [onVideoElement]);

  return (
    <video
      ref={videoRef}
      aria-label={label}
      autoPlay
      muted
      playsInline
      className={`-scale-x-100 object-cover ${className}`}
    />
  );
}
