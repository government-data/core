/**
 * A person's advisor link and supervised offices (decision 0098), for
 * administrators: the quality module's routes.
 */
import { request } from "./http";

export interface AdvisorLink {
  /** The advisor code; null when unlinked. */
  advisor: string | null;
  /** `email` (matched with the advisors' directory), `admin` or `none`. */
  source: "email" | "admin" | "none";
  /** The offices an office supervisor reads. */
  offices: string[];
}

const person = (id: string) => `/quality/people/${encodeURIComponent(id)}`;

export const advisorApi = {
  link: (id: string) => request<AdvisorLink>("GET", `${person(id)}/advisor`),
  /** An administrator's override: a code, or null to link to none. */
  override: (id: string, advisor: string | null) =>
    request<AdvisorLink>("PUT", `${person(id)}/advisor`, { advisor }),
  /** The override removed: linked by e-mail again. */
  byEmail: (id: string) => request<AdvisorLink>("DELETE", `${person(id)}/advisor`),
  setOffices: (id: string, offices: string[]) =>
    request<AdvisorLink>("PUT", `${person(id)}/offices`, { offices }),
  offices: () => request<{ offices: string[] }>("GET", "/quality/advisor-offices"),
};
