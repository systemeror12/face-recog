import type { ComplianceItemKey } from "./complianceApi.ts";
import type { ComplianceState, ItemDraft } from "./complianceDraft.ts";
import { ComplianceItemRow } from "./ComplianceItemRow.tsx";
import { SettingRow } from "./SettingRow.tsx";
import { SettingsSection } from "./SettingsSection.tsx";
import { Switch } from "./Switch.tsx";

export interface Do003ChecklistCardProps {
  state: ComplianceState;
  today: string;
  onGateChange: (enforced: boolean) => void;
  onGateReset: () => void;
  onItemChange: (item: ComplianceItemKey, value: ItemDraft) => void;
  onItemReset: (item: ComplianceItemKey) => void;
}

const GATE_ID = "do003-gate";

/** The DO 003 Compliance Gate switch and the four checklist rows (FR-002). */
export function Do003ChecklistCard({
  state,
  today,
  onGateChange,
  onGateReset,
  onItemChange,
  onItemReset,
}: Do003ChecklistCardProps) {
  return (
    <>
      <SettingsSection>
        <SettingRow
          controlId={GATE_ID}
          label="Block Kiosk launches until all four are attested"
          help="This is the DO 003 Compliance Gate. When it's off, Kiosks launch without the checklist."
          changed={state.gate.changed}
          savedValue={state.gate.saved ? "On" : "Off"}
          onReset={onGateReset}
        >
          <Switch
            id={GATE_ID}
            checked={state.gate.value}
            onChange={(event) => onGateChange(event.target.checked)}
          />
        </SettingRow>
      </SettingsSection>
      <SettingsSection
        title="Checklist"
        description="Record a date and a reference for each item. No files are uploaded."
      >
        {state.items.map((item) => (
          <ComplianceItemRow
            key={item.view.item}
            state={item}
            today={today}
            onChange={(value) => onItemChange(item.view.item, value)}
            onReset={() => onItemReset(item.view.item)}
          />
        ))}
      </SettingsSection>
    </>
  );
}
