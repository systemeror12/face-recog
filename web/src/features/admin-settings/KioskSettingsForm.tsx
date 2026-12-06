import type { DraftValue, SettingKey } from "./kioskSettingsFields.ts";
import { SETTINGS_SECTIONS, formatSettingValue } from "./kioskSettingsFields.ts";
import type { FieldState } from "./kioskSettingsDraft.ts";
import { SettingControl } from "./SettingControl.tsx";
import { SettingRow } from "./SettingRow.tsx";
import { SettingsSection } from "./SettingsSection.tsx";

export interface KioskSettingsFormProps {
  fields: FieldState[];
  /** A `Guard` sees every value but can't change one. */
  readOnly: boolean;
  onChange: (key: SettingKey, value: DraftValue) => void;
  onReset: (key: SettingKey) => void;
}

/** Grouped `Kiosk` settings rows: recognition, timing, display, retention (FR-002). */
export function KioskSettingsForm({ fields, readOnly, onChange, onReset }: KioskSettingsFormProps) {
  const byKey = new Map(fields.map((state) => [state.field.key, state]));
  return (
    <>
      {SETTINGS_SECTIONS.map((section) => (
        <SettingsSection key={section.title} title={section.title} description={section.description}>
          {section.fields.map((field) => {
            const state = byKey.get(field.key);
            if (!state) {
              return null;
            }
            const id = `setting-${field.key}`;
            return (
              <SettingRow
                key={field.key}
                controlId={id}
                label={field.label}
                help={field.help}
                changed={state.changed}
                savedValue={formatSettingValue(field, state.saved)}
                onReset={readOnly ? undefined : () => onReset(field.key)}
                error={state.error}
              >
                <SettingControl
                  id={id}
                  field={field}
                  value={state.raw}
                  disabled={readOnly}
                  invalid={state.error !== null}
                  errorId={`${id}-error`}
                  onChange={(value) => onChange(field.key, value)}
                />
              </SettingRow>
            );
          })}
        </SettingsSection>
      ))}
    </>
  );
}
