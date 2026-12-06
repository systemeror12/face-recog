import { useQuery } from "@tanstack/react-query";

import { apiFetch } from "../../lib/api.ts";

/** The four DepEd DO 003 checklist items (`ComplianceItem` in `src/settings/compliance.rs`). */
export type ComplianceItemKey =
  | "pia_completed"
  | "ai_registry_logged"
  | "privacy_notice_opt_out_active"
  | "human_oversight_attested";

export interface Attestation {
  /** `YYYY-MM-DD`. */
  date: string;
  reference: string;
  attested_by_operator_id: string;
  attested_at: string;
}

export interface ComplianceItemView {
  item: ComplianceItemKey;
  label: string;
  complete: boolean;
  attestation: Attestation | null;
}

/** Body of `GET` and `PATCH /api/settings/compliance/do003`. */
export interface ComplianceStatus {
  gate_enforced: boolean;
  complete: boolean;
  gate_passes: boolean;
  items: ComplianceItemView[];
  incomplete_items: ComplianceItemKey[];
  updated_at: string;
  updated_by_operator_id: string | null;
}

export interface AttestationInput {
  date: string;
  reference: string;
}

/** `null` clears an attestation. Items left out keep their saved state. */
export interface CompliancePatch {
  gate_enforced?: boolean;
  items?: Partial<Record<ComplianceItemKey, AttestationInput | null>>;
}

export const COMPLIANCE_PATH = "/api/settings/compliance/do003";
export const COMPLIANCE_QUERY_KEY = ["settings", "compliance", "do003"] as const;

/** `GET /api/settings/compliance/do003`. Needs `settings.institution.manage`. */
export function useCompliance() {
  return useQuery({
    queryKey: COMPLIANCE_QUERY_KEY,
    queryFn: ({ signal }) => apiFetch<ComplianceStatus>(COMPLIANCE_PATH, { signal }),
  });
}

/** `PATCH /api/settings/compliance/do003`. Audited. */
export function saveCompliance(patch: CompliancePatch, reason: string) {
  return apiFetch<ComplianceStatus>(COMPLIANCE_PATH, {
    method: "PATCH",
    json: { ...patch, reason },
  });
}
