import { useEffect, useRef } from "react";

export interface CameraPreviewProps {
  stream: MediaStream;
  label: string;
  className?: string;
}

/**
 * Live, muted, mirrored camera preview. Frames stay in the browser: nothing
 * here records or uploads a snapshot (NFR-004).
 */
export function CameraPreview({ stream, label, className = "" }: CameraPreviewProps) {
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
