let cached: string[] | null = null;

/** IANA time zone names this browser knows, for suggestions. The server has the final say. */
export function timeZoneNames(): string[] {
  if (cached === null) {
    cached = typeof Intl.supportedValuesOf === "function" ? Intl.supportedValuesOf("timeZone") : [];
  }
  return cached;
}
