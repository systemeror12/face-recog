import { UpcomingPage } from "../../components/UpcomingPage.tsx";

/** `/audit`, guarded by `audit.view`. Placeholder. */
export function AuditLogPage() {
  return (
    <UpcomingPage
      title="Audit Log"
      description="Entries are only ever added. Nobody can edit or remove one, Admins included."
    />
  );
}
