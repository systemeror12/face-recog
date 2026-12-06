import type { OperatorListItem } from "./operatorsApi.ts";

/** When the lock lifts, in epoch ms, from the seconds the server reported at `fetchedAt`. */
export function lockDeadline(operator: OperatorListItem, fetchedAt: number): number | null {
  return operator.retry_after_secs === null ? null : fetchedAt + operator.retry_after_secs * 1000;
}
