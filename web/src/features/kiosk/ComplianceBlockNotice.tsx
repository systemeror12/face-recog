import { ShieldAlert } from "lucide-react";
import { Link } from "react-router";

import { Notice } from "../../components/Notice.tsx";
import { PATHS } from "../../navigation.ts";
import type { MissingComplianceItem } from "./kioskApi.ts";

export interface ComplianceBlockNoticeProps {
  missing: MissingComplianceItem[];
  /** Whether this `Operator` may open the checklist (`settings.institution.manage`). */
  canOpenChecklist: boolean;
}

/** The DO 003 Compliance Gate refused (or will refuse) activation (FR-001). */
export function ComplianceBlockNotice({ missing, canOpenChecklist }: ComplianceBlockNoticeProps) {
  return (
    <Notice
      tone="stop"
      icon={ShieldAlert}
      role="alert"
      title="This Kiosk can't start until the DO 003 checklist is complete."
      className="mb-5"
    >
      {missing.length > 0 && (
        <p>Missing: {missing.map((item) => item.label).join(", ")}.</p>
      )}
      {canOpenChecklist ? (
        <p>
          <Link to={PATHS.compliance} className="font-medium text-link hover:underline">
            Open the DO 003 checklist
          </Link>
        </p>
      ) : (
        <p className="text-muted">Ask an Admin to complete it.</p>
      )}
    </Notice>
  );
}
