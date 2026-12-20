/** An `LRN` has 12 digits. */
const LRN_DIGITS = 12;
/** Plain numbers longer than this are hidden while typing, before they reach 12 digits. */
const MAX_SHOWN_DIGITS = 7;

/** Whether `text` holds 12 or more digits in a row, also when spaced or dashed. */
export function containsLrn(text: string): boolean {
  return new RegExp(`(?:\\d[\\s-]*){${LRN_DIGITS}}`).test(text);
}

/**
 * Whether free text carries an `LRN`: 12 or more digits in a row, or the word
 * `LRN` followed by a number. The server refuses the second one in any field
 * of an offline entry.
 */
export function holdsLrn(text: string): boolean {
  return containsLrn(text) || /(?<![\p{L}\p{N}])lrn[^\p{L}\p{N}]*\p{N}/iu.test(text);
}

/**
 * Whether the search text must be hidden on the public `Kiosk` screen
 * (NFR-003, FR-3 D1): it is marked as an `LRN`, holds one, or is a plain
 * number long enough to be an unfinished one. Short numeric IDs and dashed
 * ones such as `2026-00142` stay readable.
 */
export function shouldConceal(text: string): boolean {
  const trimmed = text.trim();
  if (/^lrn\b/i.test(trimmed) || containsLrn(trimmed)) {
    return true;
  }
  const digits = trimmed.replace(/\s/g, "");
  return /^\d+$/.test(digits) && digits.length > MAX_SHOWN_DIGITS;
}
