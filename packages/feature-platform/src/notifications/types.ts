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
