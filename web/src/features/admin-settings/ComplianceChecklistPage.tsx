import { useQueryClient } from "@tanstack/react-query";
import { ShieldCheck, TriangleAlert } from "lucide-react";
import { useCallback, useState } from "react";

import { Notice } from "../../components/Notice.tsx";
import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import { AuditToast } from "./AuditToast.tsx";
import { COMPLIANCE_QUERY_KEY, type ComplianceStatus, saveCompliance, useCompliance } from "./complianceApi.ts";
import {
  changedCount,
  complianceChanges,
  compliancePatch,
  type ComplianceDraft,
  describeCompliance,
  EMPTY_COMPLIANCE_DRAFT,
  isSavable,
  localToday,
} from "./complianceDraft.ts";
import { Do003ChecklistCard } from "./Do003ChecklistCard.tsx";
import { DraftActions } from "./DraftActions.tsx";
import { LoadError } from "./LoadError.tsx";
import { ReasonDialog } from "./ReasonDialog.tsx";

const TITLE = "DO 003 checklist";

function GateStatus({ status }: { status: ComplianceStatus }) {
  if (status.gate_passes) {
    return (
      <Notice tone="neutral" icon={ShieldCheck} role="status" title="Kiosks can launch." className="mb-5">
        <p className="text-muted">
          {status.gate_enforced
            ? "All four items are attested."
            : "The gate is off, so Kiosks launch without the checklist."}
        </p>
      </Notice>
    );
  }
  const missing = status.incomplete_items.length;
  return (
    <Notice tone="stop" icon={TriangleAlert} role="status" title="Kiosk launches are blocked." className="mb-5">
      <p className="text-muted">
        {missing === 1 ? "1 item still needs" : `${missing} items still need`} an attestation.
      </p>
    </Notice>
  );
}

/**
 * `/compliance`, guarded by `settings.institution.manage` (FR-002, NFR-005).
 * The DepEd DO 003 checklist and its Compliance Gate.
 */
export function ComplianceChecklistPage() {
  const compliance = useCompliance();
  const queryClient = useQueryClient();
  const [today] = useState(localToday);
  const [draft, setDraft] = useState<ComplianceDraft>(EMPTY_COMPLIANCE_DRAFT);
  const [confirming, setConfirming] = useState(false);
  const [toast, setToast] = useState<string | null>(null);
  const dismissToast = useCallback(() => setToast(null), []);

  const state = compliance.data ? describeCompliance(compliance.data, draft, today) : null;
  const count = state ? changedCount(state) : 0;

  async function save(reason: string) {
    if (!state) {
      return;
    }
    const updated = await saveCompliance(compliancePatch(state), reason);
    queryClient.setQueryData(COMPLIANCE_QUERY_KEY, updated);
    setDraft(EMPTY_COMPLIANCE_DRAFT);
    setConfirming(false);
    setToast("Saved the DO 003 checklist.");
  }

  const actions =
    state && count > 0 ? (
      <DraftActions
        count={count}
        canSave={isSavable(state)}
        onDiscard={() => setDraft(EMPTY_COMPLIANCE_DRAFT)}
        onSave={() => setConfirming(true)}
      />
    ) : undefined;

  return (
    <PageFrame title={TITLE} actions={actions} narrow>
      <PageHeader title={TITLE}>Kiosks can't launch until each item is attested.</PageHeader>
      <Notice tone="warn" icon={TriangleAlert} title="DepEd schools keep the gate on." className="mb-5">
        <p className="text-muted">
          DO 003, s. 2026 restricts student facial recognition in basic education. Only CHED or
          mixed schools should turn it off.
        </p>
      </Notice>
      {compliance.isPending && <p className="text-muted">Loading the checklist…</p>}
      {compliance.isError && (
        <LoadError what="The checklist" error={compliance.error} onRetry={() => void compliance.refetch()} />
      )}
      {compliance.data && state && (
        <>
          <GateStatus status={compliance.data} />
          <Do003ChecklistCard
            state={state}
            today={today}
            onGateChange={(enforced) => setDraft((current) => ({ ...current, gate: enforced }))}
            onGateReset={() => setDraft((current) => ({ ...current, gate: undefined }))}
            onItemChange={(item, value) =>
              setDraft((current) => ({ ...current, items: { ...current.items, [item]: value } }))
            }
            onItemReset={(item) =>
              setDraft((current) => {
                const items = { ...current.items };
                delete items[item];
                return { ...current, items };
              })
            }
          />
        </>
      )}
      {confirming && state && (
        <ReasonDialog
          title="Save the checklist"
          confirmLabel="Save changes"
          changes={complianceChanges(state)}
          onCancel={() => setConfirming(false)}
          onConfirm={save}
        />
      )}
      {toast && <AuditToast message={toast} onDismiss={dismissToast} />}
    </PageFrame>
  );
}
