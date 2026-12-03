/**
 * A dataset's dashboard is BI's (decision 0103): the BI module's quality
 * dashboard, `qd-quality-es`, with the dataset chosen in its dataset filter
 * through Superset's `native_filters` parameter (as the campaigns' digest
 * links the advisors' one), linked only for whoever may open BI.
 */

/** The data quality dashboard, a page of the BI module on this site. */
export const QUALITY_DASHBOARD = "/bi/superset/dashboard/qd-quality-es/";
/** Its dataset filter (the module's `NATIVE_FILTER-<key>`), on column `dataset`. */
const DATASET_FILTER = "NATIVE_FILTER-dataset";
/** Where the BI module's pages are: its menu entry's path. */
const BI = "/bi/";

/** `raw` as a rison string, quoted. */
const rison = (raw: string) => `'${raw.replace(/!/g, "!!").replace(/'/g, "!'")}'`;

/** `raw` percent-encoded for a query value, every character but the unreserved. */
const encoded = (raw: string) =>
  encodeURIComponent(raw).replace(
    /[!'()*]/g,
    (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`,
  );

/** The quality dashboard's path with its dataset filter set to `dataset`. */
export function qualityDashboard(dataset: string): string {
  const v = rison(dataset);
  const filters =
    `(${DATASET_FILTER}:(extraFormData:(filters:!((col:dataset,op:IN,val:!(${v})))),` +
    `filterState:(label:${v},validateStatus:!f,value:!(${v})),id:${DATASET_FILTER},ownState:()))`;
  return `${QUALITY_DASHBOARD}?native_filters=${encoded(filters)}`;
}

/** One of the person's apps, as `/api/settings/account/apps` lists them. */
interface App {
  kind?: string;
  url?: string;
}

/**
 * Whether the person may open BI: the BI module is among their apps (the
 * avatar's menu lists it only to whoever holds the action its entry
 * requires). It hides a link and grants nothing: Superset asks again.
 */
export async function opensBi(): Promise<boolean> {
  const r = await fetch("/api/settings/account/apps", { credentials: "same-origin" });
  if (!r.ok) return false;
  const { apps } = (await r.json()) as { apps?: App[] };
  return (apps ?? []).some((a) => a.kind === "module" && !!a.url?.startsWith(BI));
}
