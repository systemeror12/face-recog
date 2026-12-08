import type { StatusTone } from "../../components/StatusDot.tsx";
import type { AcademicLevel, AttendanceRecordView, AttendanceStatus, PersonnelSubtype } from "./realtimeApi.ts";

const LEVELS: Record<AcademicLevel, string> = {
  elementary: "Elementary",
  jhs: "JHS",
  shs: "SHS",
  college: "College",
};

const SUBTYPES: Record<PersonnelSubtype, string> = {
  faculty: "Faculty",
  non_teaching: "Non-Teaching",
};

/** Glossary name of the `Person` type, with level or subtype, such as `Student · SHS`. */
export function personTypeLabel(record: AttendanceRecordView): string {
  switch (record.person_type) {
    case "student":
      return record.academic_level ? `Student · ${LEVELS[record.academic_level]}` : "Student";
    case "personnel":
      return record.personnel_subtype ? `Personnel · ${SUBTYPES[record.personnel_subtype]}` : "Personnel";
    case "visitor":
      return "Visitor";
  }
}

export const STATUS_LABELS: Record<AttendanceStatus, { label: string; tone: StatusTone }> = {
  open: { label: "On campus", tone: "running" },
  closed: { label: "Checked out", tone: "idle" },
  missed_checkout: { label: "Missed check-out", tone: "pending" },
  voided: { label: "Undone", tone: "idle" },
};

function formatter(options: Intl.DateTimeFormatOptions, timeZone: string): Intl.DateTimeFormat {
  try {
    return new Intl.DateTimeFormat(undefined, { ...options, timeZone });
  } catch {
    return new Intl.DateTimeFormat(undefined, options);
  }
}

/** Short time in the school's time zone, such as `7:02 AM`. */
export function formatSchoolTime(iso: string, timeZone: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) {
    return "";
  }
  return formatter({ hour: "numeric", minute: "2-digit" }, timeZone).format(date);
}

/** An operational day (`YYYY-MM-DD`) as a long date, such as `Tuesday, December 8`. */
export function formatDayLabel(date: string): string {
  const parsed = new Date(`${date}T12:00:00Z`);
  if (Number.isNaN(parsed.getTime())) {
    return date;
  }
  return formatter({ weekday: "long", month: "long", day: "numeric" }, "UTC").format(parsed);
}
