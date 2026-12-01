/** The time zone select's options: loose names first, then one group per region. */
export interface ZoneList {
  /** Shown at the top, ungrouped: UTC, a saved value the browser does not list, names without a region. */
  top: string[];
  /** The IANA names grouped by the part before the first "/", regions and names sorted. */
  groups: { region: string; zones: string[] }[];
}

/** The IANA names the browser knows; empty on a browser without `Intl.supportedValuesOf`. */
export function browserZones(): string[] {
  const intl = Intl as { supportedValuesOf?: (key: string) => string[] };
  try {
    return intl.supportedValuesOf?.("timeZone") ?? [];
  } catch {
    return [];
  }
}

/**
 * Builds the select's options from the browser's zones. "UTC" is always
 * first (browsers often leave it out), and `current` is always present so
 * the saved value can be shown and saved again.
 */
export function zoneList(zones: readonly string[], current: string): ZoneList {
  const byRegion = new Map<string, string[]>();
  const loose: string[] = [];
  for (const zone of new Set(zones)) {
    if (zone === "UTC") continue;
    const slash = zone.indexOf("/");
    if (slash < 0) {
      loose.push(zone);
      continue;
    }
    const region = zone.slice(0, slash);
    const list = byRegion.get(region) ?? [];
    list.push(zone);
    byRegion.set(region, list);
  }
  const top = ["UTC"];
  const saved = current.trim();
  if (saved && saved !== "UTC" && !zones.includes(saved)) top.push(saved);
  top.push(...loose.sort());
  const groups = [...byRegion.entries()]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([region, list]) => ({ region, zones: list.sort() }));
  return { top, groups };
}
