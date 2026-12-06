/**
 * Admin page entry points wired into `src/routes.tsx`. The routes and their
 * permission guards stay fixed. Replace the page components behind these
 * exports without changing the export names.
 *
 * - `KioskSettingsPage`: `/settings`, needs `settings.kiosk.view`.
 * - `ComplianceChecklistPage`: `/compliance`, needs `settings.institution.manage`.
 * - `OperatorsPage`: `/operators`, needs `operators.manage`.
 * - `AuditLogPage`: `/audit`, needs `audit.view`.
 */
export { AuditLogPage } from "./AuditLogPage.tsx";
export { ComplianceChecklistPage } from "./ComplianceChecklistPage.tsx";
export { KioskSettingsPage } from "./KioskSettingsPage.tsx";
export { OperatorsPage } from "./OperatorsPage.tsx";
