import type { DraftValue, FieldSpec } from "./kioskSettingsFields.ts";
import { INPUT_CLASS } from "./inputStyles.ts";
import { Switch } from "./Switch.tsx";
import { timeZoneNames } from "./timeZones.ts";

export interface SettingControlProps {
  id: string;
  field: FieldSpec;
  value: DraftValue;
  disabled: boolean;
  invalid: boolean;
  /** Id of the row's error message. */
  errorId: string;
  onChange: (value: DraftValue) => void;
}

/** The input for one `Kiosk` setting, picked by its kind. */
export function SettingControl({ id, field, value, disabled, invalid, errorId, onChange }: SettingControlProps) {
  const describedBy = invalid ? errorId : undefined;
  const text = typeof value === "string" ? value : "";

  switch (field.kind) {
    case "switch":
      return (
        <Switch
          id={id}
          checked={value === true}
          disabled={disabled}
          onChange={(event) => onChange(event.target.checked)}
        />
      );
    case "threshold": {
      const readout = Number(text);
      return (
        <span className="flex items-center gap-3">
          <input
            id={id}
            type="range"
            min={field.min}
            max={field.max}
            step={field.step}
            value={text}
            disabled={disabled}
            aria-describedby={describedBy}
            onChange={(event) => onChange(event.target.value)}
            className="w-[180px] accent-action disabled:cursor-not-allowed disabled:opacity-60"
          />
          <output
            htmlFor={id}
            className="inline-grid h-7 min-w-[52px] place-items-center rounded-md border border-line bg-subtle px-2 text-[13px] font-medium tabular-nums"
          >
            {Number.isFinite(readout) ? readout.toFixed(2) : text}
          </output>
        </span>
      );
    }
    case "integer":
      return (
        <span className="flex items-center gap-2">
          <input
            id={id}
            type="number"
            inputMode="numeric"
            min={field.min}
            max={field.max}
            step={field.step}
            value={text}
            disabled={disabled}
            aria-invalid={invalid || undefined}
            aria-describedby={describedBy}
            onChange={(event) => onChange(event.target.value)}
            className={`${INPUT_CLASS} w-[104px] text-right tabular-nums`}
          />
          <span className="w-[52px] text-[13px] text-muted">{field.unit}</span>
        </span>
      );
    case "time":
      return (
        <input
          id={id}
          type="time"
          value={text}
          disabled={disabled}
          aria-invalid={invalid || undefined}
          aria-describedby={describedBy}
          onChange={(event) => onChange(event.target.value)}
          className={`${INPUT_CLASS} w-[120px] tabular-nums`}
        />
      );
    case "timezone": {
      const listId = `${id}-options`;
      return (
        <>
          <input
            id={id}
            type="text"
            list={listId}
            autoComplete="off"
            spellCheck={false}
            value={text}
            disabled={disabled}
            aria-invalid={invalid || undefined}
            aria-describedby={describedBy}
            onChange={(event) => onChange(event.target.value)}
            className={`${INPUT_CLASS} w-[220px]`}
          />
          <datalist id={listId}>
            {timeZoneNames().map((name) => (
              <option key={name} value={name} />
            ))}
          </datalist>
        </>
      );
    }
  }
}
