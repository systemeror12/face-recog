import { Button } from "../../components/Button.tsx";

export interface DraftActionsProps {
  count: number;
  onDiscard: () => void;
  onSave: () => void;
  /** Disables Save while a draft value is invalid. */
  canSave?: boolean;
}

/** Top-bar unsaved-change count, Discard, and Save changes. */
export function DraftActions({ count, onDiscard, onSave, canSave = true }: DraftActionsProps) {
  return (
    <>
      <p role="status" className="text-[13px] font-semibold text-pending tabular-nums">
        {count === 1 ? "1 unsaved change" : `${count} unsaved changes`}
      </p>
      <Button size="sm" variant="ghost" onClick={onDiscard}>
        Discard
      </Button>
      <Button size="sm" variant="primary" onClick={onSave} disabled={!canSave}>
        Save changes
      </Button>
    </>
  );
}
