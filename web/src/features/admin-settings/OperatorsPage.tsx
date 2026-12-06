import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useState } from "react";

import { PageFrame } from "../../components/PageFrame.tsx";
import { PageHeader } from "../../components/PageHeader.tsx";
import type { Permission } from "../auth/index.ts";
import { AuditToast } from "./AuditToast.tsx";
import type { ChangeLine } from "./changes.ts";
import { LoadError } from "./LoadError.tsx";
import { LockedOperatorsCard } from "./LockedOperatorsCard.tsx";
import { OperatorList } from "./OperatorList.tsx";
import {
  OPERATORS_QUERY_KEY,
  type OperatorListItem,
  setOperatorPermissions,
  unlockOperator,
  useOperators,
} from "./operatorsApi.ts";
import { PERMISSION_LABELS } from "./permissionLabels.ts";
import { ReasonDialog } from "./ReasonDialog.tsx";

const TITLE = "Operators";

type PendingChange =
  | { kind: "unlock"; operator: OperatorListItem }
  | { kind: "permission"; operator: OperatorListItem; permission: Permission; granted: boolean };

const onOff = (value: boolean) => (value ? "On" : "Off");

function dialogCopy(change: PendingChange): { title: string; confirmLabel: string; changes: ChangeLine[] } {
  if (change.kind === "unlock") {
    return {
      title: `Unlock ${change.operator.display_name}`,
      confirmLabel: "Unlock",
      changes: [{ label: "Sign-in", before: "Locked out", after: "Can sign in" }],
    };
  }
  return {
    title: "Change this permission",
    confirmLabel: "Change permission",
    changes: [
      {
        label: `${PERMISSION_LABELS[change.permission]} for ${change.operator.display_name}`,
        before: onOff(!change.granted),
        after: onOff(change.granted),
      },
    ],
  };
}

/**
 * `/operators`, guarded by `operators.manage` (NFR-001, NFR-002, NFR-005).
 * Unlocks locked-out `Operators` and adjusts permission switches.
 */
export function OperatorsPage() {
  const operators = useOperators();
  const queryClient = useQueryClient();
  const [pending, setPending] = useState<PendingChange | null>(null);
  const [toast, setToast] = useState<string | null>(null);
  const dismissToast = useCallback(() => setToast(null), []);
  const refresh = useCallback(
    () => void queryClient.invalidateQueries({ queryKey: OPERATORS_QUERY_KEY }),
    [queryClient],
  );

  async function confirm(reason: string) {
    if (!pending) {
      return;
    }
    const name = pending.operator.display_name;
    if (pending.kind === "unlock") {
      await unlockOperator(pending.operator.id, reason);
      setToast(`${name} can sign in again.`);
    } else {
      const next = { ...pending.operator.overrides, [pending.permission]: pending.granted };
      await setOperatorPermissions(pending.operator.id, next, reason);
      setToast(`${PERMISSION_LABELS[pending.permission]} turned ${pending.granted ? "on" : "off"} for ${name}.`);
    }
    await queryClient.invalidateQueries({ queryKey: OPERATORS_QUERY_KEY });
    setPending(null);
  }

  const copy = pending ? dialogCopy(pending) : null;

  return (
    <PageFrame title={TITLE} narrow>
      <PageHeader title={TITLE}>
        Everyone who can sign in. Role presets set the defaults; switches adjust one person.
      </PageHeader>
      {operators.isPending && <p className="text-muted">Loading Operators…</p>}
      {operators.isError && (
        <LoadError what="Operators" error={operators.error} onRetry={() => void operators.refetch()} />
      )}
      {operators.data && (
        <>
          <LockedOperatorsCard
            operators={operators.data}
            fetchedAt={operators.dataUpdatedAt}
            onUnlock={(operator) => setPending({ kind: "unlock", operator })}
            onExpired={refresh}
          />
          <OperatorList
            operators={operators.data}
            fetchedAt={operators.dataUpdatedAt}
            onPermissionChange={(operator, permission, granted) =>
              setPending({ kind: "permission", operator, permission, granted })
            }
          />
        </>
      )}
      {pending && copy && (
        <ReasonDialog
          title={copy.title}
          confirmLabel={copy.confirmLabel}
          changes={copy.changes}
          onCancel={() => setPending(null)}
          onConfirm={confirm}
        />
      )}
      {toast && <AuditToast message={toast} onDismiss={dismissToast} />}
    </PageFrame>
  );
}
