/**
 * The notifications as the API gives them (decision 0113): a keyed
 * operation of the core or a module, in both languages.
 */

export type NotificationState = "running" | "done" | "failed" | "notice";

/** A text in both of the platform's languages. */
export interface Texts {
  es: string;
  en: string;
}

export interface NotificationProgress {
  stage: Texts | null;
  /** `step` of `steps`, when the operation counts them. */
  step: number | null;
  steps: number | null;
}

/** One fact listed under a notification when it is opened. */
export interface NotificationFact {
  label: Texts;
  /** Plain text, shown as is; a UTC moment or a shell path when `kind` says so. */
  value: string;
  /** `time` (shown in the page's language and zone) or `link` (offered to
   *  open); absent for a plain text. */
  kind?: "time" | "link";
}

/** What the person did with it. */
export interface Personal {
  read_at: string | null;
  dismissed_at: string | null;
}

export interface NotificationItem {
  id: string;
  key: string;
  producer: string;
  state: NotificationState;
  title: Texts;
  detail: Texts | null;
  progress: NotificationProgress | null;
  /** A path of the shell. */
  link: string | null;
  /** What it lists when opened (absent from an older core). */
  facts?: NotificationFact[];
  created_at: string;
  updated_at: string;
  state_changed_at: string;
  /** Its last change (the stream's event id). */
  seq: number;
  /** Removed by its producer (only on the stream). */
  removed: boolean;
  /** Absent on a live event: the browser keeps what it knew. */
  personal?: Personal;
}

/** `GET /notifications`. */
export interface NotificationsList {
  items: NotificationItem[];
  unread: number;
  /** Open the stream after this. */
  last_event_id: number;
}
