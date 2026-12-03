/**
 * Campaigns as a form edits them (decision 0098, rulings 5 to 7): the
 * API's campaign turned into text fields and back, with the first
 * problem the form has, before the API checks again. Lists are typed one
 * per line or separated by commas. Pure.
 */

import { type components } from "@knime-orchestador/api-client";

export type Campaign = components["schemas"]["Campaign"];
export type CampaignOut = components["schemas"]["CampaignOut"];
export type CampaignView = components["schemas"]["CampaignView"];
export type ApprovalOut = components["schemas"]["ApprovalOut"];

export const RULE_KINDS = ["fields", "rules", "dimensions"] as const;
export const ADVISOR_KINDS = ["all", "office", "list"] as const;
export const GOAL_KINDS = ["close_percent", "score_at_least"] as const;
export const EVERY = ["weekly", "daily", "once"] as const;
export const DIMENSIONS = [
  "completeness",
  "consistency",
  "accuracy",
  "validity",
  "timeliness",
  "uniqueness",
] as const;
export const TIMEZONE = "America/Bogota";

export interface CampaignForm {
  name: string;
  datasets: string[];
  ruleKind: (typeof RULE_KINDS)[number];
  /** Rule ids or fields, as typed. */
  ruleItems: string;
  dimensions: string[];
  advisorKind: (typeof ADVISOR_KINDS)[number];
  office: string;
  /** Advisor codes, as typed. */
  advisors: string;
  startsOn: string;
  endsOn: string;
  goalKind: (typeof GOAL_KINDS)[number];
  target: string;
  every: (typeof EVERY)[number];
  weeks: string;
  weekday: string;
  time: string;
  timezone: string;
  afterCut: boolean;
  reminder: boolean;
  reminderDays: string;
}

/** Why the form cannot be sent: the field at fault. */
export type Problem =
  "name" | "datasets" | "rules" | "advisors" | "dates" | "goal" | "weeks" | "time" | "reminder";

/** A new campaign: weekly on Monday at 08:00, nothing else on. */
export function emptyForm(): CampaignForm {
  return {
    name: "",
    datasets: [],
    ruleKind: "fields",
    ruleItems: "",
    dimensions: [],
    advisorKind: "all",
    office: "",
    advisors: "",
    startsOn: "",
    endsOn: "",
    goalKind: "close_percent",
    target: "",
    every: "weekly",
    weeks: "1",
    weekday: "1",
    time: "08:00",
    timezone: TIMEZONE,
    afterCut: false,
    reminder: false,
    reminderDays: "3",
  };
}

/** Items typed one per line or separated by commas, each once. */
export function listOf(text: string): string[] {
  const items = text
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
  return [...new Set(items)];
}

/** The form of a stored campaign. */
export function formOf(c: Campaign): CampaignForm {
  const f = emptyForm();
  const s = c.schedule;
  return {
    ...f,
    name: c.name,
    datasets: [...c.datasets],
    ruleKind: c.rules.kind,
    ruleItems:
      c.rules.kind === "rules"
        ? c.rules.rules.join("\n")
        : c.rules.kind === "fields"
          ? c.rules.fields.join("\n")
          : "",
    dimensions: c.rules.kind === "dimensions" ? [...c.rules.dimensions] : [],
    advisorKind: c.advisors.kind,
    office: c.advisors.kind === "office" ? c.advisors.office : "",
    advisors: c.advisors.kind === "list" ? c.advisors.advisors.join("\n") : "",
    startsOn: c.starts_on,
    endsOn: c.ends_on,
    goalKind: c.goal.kind,
    target: String(c.goal.target),
    every: s.every,
    weeks: String(s.weeks ?? 1),
    weekday: String(s.weekday ?? 1),
    time: s.time,
    timezone: s.timezone ?? TIMEZONE,
    afterCut: s.after_cut ?? false,
    reminder: s.reminder_days != null,
    reminderDays: String(s.reminder_days ?? f.reminderDays),
  };
}

const whole = (text: string, min: number, max: number): number | undefined => {
  const t = text.trim();
  if (!/^\d+$/.test(t)) return undefined;
  const n = Number(t);
  return n >= min && n <= max ? n : undefined;
};

function rulesOf(f: CampaignForm): Campaign["rules"] | undefined {
  if (f.ruleKind === "dimensions") {
    return f.dimensions.length ? { kind: "dimensions", dimensions: f.dimensions } : undefined;
  }
  const items = listOf(f.ruleItems);
  if (!items.length) return undefined;
  return f.ruleKind === "rules"
    ? { kind: "rules", rules: items }
    : { kind: "fields", fields: items };
}

function advisorsOf(f: CampaignForm): Campaign["advisors"] | undefined {
  if (f.advisorKind === "all") return { kind: "all" };
  if (f.advisorKind === "office") {
    return f.office.trim() ? { kind: "office", office: f.office.trim() } : undefined;
  }
  const codes = listOf(f.advisors);
  return codes.length ? { kind: "list", advisors: codes } : undefined;
}

/** Days from `a` to `b` (`YYYY-MM-DD`). */
const span = (a: string, b: string) => (Date.parse(b) - Date.parse(a)) / 86_400_000;

/** The API's body for the form, or the first problem it has. */
export function bodyOf(f: CampaignForm): { body: Campaign } | { problem: Problem } {
  if (!f.name.trim()) return { problem: "name" };
  if (!f.datasets.length) return { problem: "datasets" };
  const rules = rulesOf(f);
  if (!rules) return { problem: "rules" };
  const advisors = advisorsOf(f);
  if (!advisors) return { problem: "advisors" };
  const days = span(f.startsOn, f.endsOn);
  if (!(days >= 0 && days <= 366)) return { problem: "dates" };
  const target = Number(f.target.trim().replace(",", "."));
  if (!f.target.trim() || !(target > 0 && target <= 100)) return { problem: "goal" };
  const weeks = whole(f.weeks, 1, 12);
  if (f.every === "weekly" && weeks === undefined) return { problem: "weeks" };
  if (!/^([01]\d|2[0-3]):[0-5]\d$/.test(f.time.trim())) return { problem: "time" };
  const reminder = f.reminder ? whole(f.reminderDays, 1, 60) : null;
  if (reminder === undefined || (reminder !== null && reminder >= days)) {
    return { problem: "reminder" };
  }
  return {
    body: {
      name: f.name.trim(),
      datasets: f.datasets,
      rules,
      advisors,
      starts_on: f.startsOn,
      ends_on: f.endsOn,
      goal: { kind: f.goalKind, target },
      schedule: {
        every: f.every,
        weeks: weeks ?? 1,
        weekday: Number(f.weekday),
        time: f.time.trim(),
        timezone: f.timezone.trim() || TIMEZONE,
        after_cut: f.afterCut,
        reminder_days: reminder,
      },
    },
  };
}

/** The refusal's code from the API's body, if it has one. */
export function refusalOf(body: unknown): string | undefined {
  const error = (body as { error?: unknown } | undefined)?.error;
  return typeof error === "string" ? error : undefined;
}

export type CampaignTab = "summary" | "scope" | "when" | "deliveries";

/** What the path opens over the list: `new`, `<id>` or `<id>/edit`. */
export function dialogOf(rest: string | undefined): { id?: string; tab?: CampaignTab } | undefined {
  const [first, second] = (rest ?? "").split("/").filter(Boolean);
  if (!first) return undefined;
  if (first === "new") return {};
  return { id: first, tab: second === "edit" ? "scope" : "summary" };
}
