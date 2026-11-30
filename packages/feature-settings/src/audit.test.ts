import { describe, expect, it } from "vitest";
import { setLang } from "@knime-orchestador/i18n";
import {
  auditQuery,
  datasetOf,
  EVENT_TYPES,
  kindOf,
  labelOf,
  NO_FILTERS,
  range,
  VIEWED,
  type AuditFilters,
} from "./audit";
import en from "./locales/en.json";
import es from "./locales/es.json";

const now = new Date(2026, 10, 30, 12, 0, 0);
const nowSecs = Math.floor(now.getTime() / 1000);
const params = (q: string) => Object.fromEntries(new URLSearchParams(q));

describe("the audit filters as the API's query", () => {
  it("asks for the last week by default, a page at a time", () => {
    expect(params(auditQuery(NO_FILTERS, now))).toEqual({
      limit: "50",
      from: String(nowSecs - 7 * 24 * 3600),
    });
  });

  it("takes two dates as whole days, the last one included", () => {
    const f: AuditFilters = {
      ...NO_FILTERS,
      period: "custom",
      from: "2026-11-01",
      to: "2026-11-02",
    };
    const { from, to } = range(f, now);
    expect(from).toBe(new Date(2026, 10, 1).getTime() / 1000);
    expect(to).toBe(new Date(2026, 10, 3).getTime() / 1000);
    expect(range({ ...f, from: "", to: "" }, now)).toEqual({ from: undefined, to: undefined });
  });

  it("sends who, the resource, the type and the page after an event", () => {
    const f: AuditFilters = {
      ...NO_FILTERS,
      period: "day",
      type: "login_failed",
      who: "  ana ",
      resource: "source/",
    };
    expect(params(auditQuery(f, now, { before: "e-9" }))).toEqual({
      limit: "50",
      from: String(nowSecs - 24 * 3600),
      event_type: "login_failed",
      actor: "ana",
      resource: "source/",
      before: "e-9",
    });
  });

  it("puts the tab's own type before the filter's", () => {
    const f: AuditFilters = { ...NO_FILTERS, type: "login_failed" };
    expect(params(auditQuery(f, now, { fixedType: VIEWED })).event_type).toBe(VIEWED);
  });
});

describe("what a row reads from its resource", () => {
  it("names the dataset of a dataset's, catalog's or pipeline's resource", () => {
    expect(datasetOf("pipeline/loans")).toBe("loans");
    expect(datasetOf("catalog/loans/rules")).toBe("loans");
    expect(datasetOf("source/core")).toBeNull();
    expect(datasetOf(null)).toBeNull();
  });

  it("takes a view's kind from the resource's first part", () => {
    expect(kindOf("lake/gold.indicators")).toBe("lake");
    expect(kindOf(undefined)).toBe("");
  });
});

describe("the labels", () => {
  it("has one for every event type, in both languages", () => {
    for (const type of EVENT_TYPES) {
      expect(en.audit.type).toHaveProperty(type);
      expect(es.audit.type).toHaveProperty(type);
    }
  });

  it("shows an unknown key as itself", () => {
    setLang("en");
    expect(labelOf("type", "login_failed")).toBe("Sign-in failed");
    expect(labelOf("purpose", "a_purpose_no_longer_offered")).toBe("a_purpose_no_longer_offered");
  });
});
