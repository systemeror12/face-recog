import { UpcomingPage } from "../../components/UpcomingPage.tsx";

/** `/compliance`, guarded by `settings.institution.manage`. Placeholder. */
export function ComplianceChecklistPage() {
  return (
    <UpcomingPage
      title="DO 003 checklist"
      description="Kiosks can't launch until each item is attested."
    />
  );
}
