import { useQueryClient } from "@tanstack/react-query";
import { Lock } from "lucide-react";
import { useCallback, useState } from "react";

import { Notice } from "../../components/Notice.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import { useAuth } from "../auth/authContext.ts";
import { AuditToast } from "./AuditToast.tsx";
import { DraftActions } from "./DraftActions.tsx";
import { KioskSettingsForm } from "./KioskSettingsForm.tsx";
import { KIOSK_SETTINGS_QUERY_KEY, saveKioskSettings, useKioskSettings } from "./kioskSettingsApi.ts";
import { describeDraft, draftChanges, draftPatch, type KioskSettingsDraft } from "./kioskSettingsDraft.ts";
import type { DraftValue, SettingKey } from "./kioskSettingsFields.ts";
import { LoadError } from "./LoadError.tsx";
import { ReasonDialog } from "./ReasonDialog.tsx";

const TITLE = "Kiosk settings";

/**
 * `/settings`, guarded by `settings.kiosk.view` (FR-002, NFR-002, NFR-005).
 * An `Admin` edits and saves with a reason. A `Guard` sees it read-only.
 */
export function KioskSettingsPage() {
  const { can } = useAuth();
  const canManage = can("settings.kiosk.manage");
  const settings = useKioskSettings();
  const queryClient = useQueryClient();
  const [draft, setDraft] = useState<KioskSettingsDraft>({});
  const [confirming, setConfirming] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const dismissToast = useCallback(() => setToast(null), []);

  const fields = settings.data ? describeDraft(settings.data, draft) : [];
  const changed = fields.filter((state) => state.changed);
  const valid = changed.every((state) => state.error === null);

  function update(key: SettingKey, value: DraftValue) {
    setDraft((current) => ({ ...current, [key]: value }));
  }

  function reset(key: SettingKey) {
    setDraft((current) => {
      const next = { ...current };
      delete next[key];
      return next;
    });
  }

  async function save(reason: string) {
    const updated = await saveKioskSettings(draftPatch(fields), reason);
    queryClient.setQueryData(KIOSK_SETTINGS_QUERY_KEY, updated);
    const count = changed.length;
    setDraft({});
    setConfirming(false);
    setToast(count === 1 ? "Saved 1 Kiosk setting." : `Saved ${count} Kiosk settings.`);
  }

  const actions =
    canManage && changed.length > 0 ? (
      <DraftActions
        count={changed.length}
        canSave={valid}
        onDiscard={() => setDraft({})}
        onSave={() => setConfirming(true)}
      />
    ) : undefined;

  return (
    <PageFrame title={TITLE} actions={actions} narrow>
      <PageHeader title={TITLE}>
        These apply to every Kiosk once saved. Running Kiosks pick up changes right away.
      </PageHeader>
      {!canManage && (
        <Notice
          tone="info"
          icon={Lock}
          title="You can view these settings but not change them."
          className="mb-5"
        >
          <p className="text-muted">Only Admins can change Kiosk settings.</p>
        </Notice>
      )}
      {settings.isPending && <p className="text-muted">Loading Kiosk settings…</p>}
      {settings.isError && (
        <LoadError what="Kiosk settings" error={settings.error} onRetry={() => void settings.refetch()} />
      )}
      {settings.data && (
        <KioskSettingsForm fields={fields} readOnly={!canManage} onChange={update} onReset={reset} />
      )}
      {confirming && (
        <ReasonDialog
          title="Save Kiosk settings"
          confirmLabel="Save changes"
          changes={draftChanges(fields)}
          onCancel={() => setConfirming(false)}
          onConfirm={save}
        />
      )}
      {toast && <AuditToast message={toast} onDismiss={dismissToast} />}
    </PageFrame>
  );
}
