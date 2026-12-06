export type StatusTone = "idle" | "running" | "pending" | "blocked";

const TONES: Record<StatusTone, string> = {
  idle: "bg-faint",
  running: "bg-running shadow-[0_0_0_3px_var(--fr-running-soft)]",
  pending: "bg-pending",
  blocked: "bg-blocked",
};

/** 8px status dot: running, pending (unsaved or locked out), blocked, or idle. */
export function StatusDot({ tone, className = "" }: { tone: StatusTone; className?: string }) {
  return (
    <span aria-hidden="true" className={`size-2 flex-none rounded-full ${TONES[tone]} ${className}`} />
  );
}
