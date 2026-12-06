import { useEffect, useState } from "react";

function now(): string {
  return new Date().toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit", second: "2-digit" });
}

/** Live tabular clock in the station header. */
export function KioskClock({ className = "" }: { className?: string }) {
  const [time, setTime] = useState(now);

  useEffect(() => {
    const timer = window.setInterval(() => setTime(now()), 1000);
    return () => window.clearInterval(timer);
  }, []);

  return (
    <time aria-label="Current time" className={`text-[15px] font-medium text-[#dde1e7] tabular-nums ${className}`}>
      {time}
    </time>
  );
}
