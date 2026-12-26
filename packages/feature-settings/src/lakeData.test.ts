import { describe, expect, it } from "vitest";
import {
  bucketRows,
  bucketTone,
  catalogsLine,
  layersLine,
  lifecycleLine,
  mayHoldLayers,
  pendingLine,
  readersLine,
  ruleText,
  validDataBucket,
} from "./lakeData";
import type { DataBucket } from "./machinesApi";

const bucket = (given: Partial<DataBucket>): DataBucket => ({
  bucket: "files",
  internal: false,
  in_lake: true,
  data: true,
  pending: false,
  readers: [],
  layers: false,
  catalogs: [],
  ...given,
});

describe("data buckets", () => {
  it("names a bucket that may hold data, never an internal one", () => {
    expect(validDataBucket("files")).toBe(true);
    expect(validDataBucket("entregas-2026")).toBe(true);
    for (const bad of ["qd-lake", "qd-store-x", "ab", "Files", "-x1", "a_b"]) {
      expect(validDataBucket(bad)).toBe(false);
    }
  });

  it("says a bucket's rotation in words, or that it has none", () => {
    expect(lifecycleLine(bucket({ lifecycle: [] }))).toMatch(/none|ninguna/);
    expect(lifecycleLine(bucket({ lifecycle: null }))).toMatch(/could not|no se pudo/);
    const rule = { id: "r", prefix: "entregas/", enabled: true, expire_days: 30 };
    expect(ruleText(rule)).toMatch(/30/);
    expect(ruleText(rule)).toMatch(/entregas\//);
    expect(lifecycleLine(bucket({ lifecycle: [rule] }))).toMatch(/30/);
    expect(ruleText({ prefix: "", enabled: false, noncurrent_days: 7 })).toMatch(/7.*\(/);
    expect(ruleText({ prefix: "", enabled: true })).toBeUndefined();
    expect(ruleText({ prefix: "", enabled: true, expire_days: 1 })).toMatch(/\b1 (day|día)$/);
    expect(ruleText({ prefix: "", enabled: true, expire_days: 2 })).toMatch(/\b2 (days|días)$/);
  });

  it("names who reads a bucket, the whole bucket when no prefix", () => {
    expect(readersLine(bucket({}))).toMatch(/No source|Ninguna/);
    const read = readersLine(
      bucket({ readers: [{ module: "quality", holder: "source/a", prefix: "" }] }),
    );
    expect(read).toMatch(/source\/a/);
  });

  it("lists the data buckets first and the internal ones last", () => {
    const rows = bucketRows([
      bucket({ bucket: "qd-lake", internal: true, data: false, layers: true }),
      bucket({ bucket: "qd-store-core-backups", internal: true, data: false }),
      bucket({ bucket: "zeta", data: false }),
      bucket({ bucket: "files" }),
    ]);
    expect(rows.map((r) => r.bucket)).toEqual(["files", "zeta", "qd-lake"]);
  });

  it("lists a bucket a source asked for first, saying who and what to do", () => {
    const asked = bucket({
      bucket: "entregas",
      data: false,
      pending: true,
      in_lake: false,
      readers: [{ module: "quality", holder: "source/x", prefix: "p/" }],
    });
    const rows = bucketRows([bucket({ bucket: "files" }), asked]);
    expect(rows.map((r) => r.bucket)).toEqual(["entregas", "files"]);
    expect(pendingLine(asked)).toMatch(/source\/x \(p\/\)/);
    expect(pendingLine(asked)).not.toBe(pendingLine({ ...asked, in_lake: true }));
  });

  it("says a layers bucket, and which rules keep a data bucket from layers", () => {
    expect(mayHoldLayers("datos-a")).toBe(true);
    for (const bad of ["maint", "maint-a", "qd-lake"]) expect(mayHoldLayers(bad)).toBe(false);
    expect(layersLine(bucket({ layers: true }))).toMatch(/RustFS does not apply lifecycle/);
    expect(layersLine(bucket({ data: false }))).toBeUndefined();
    expect(layersLine(bucket({ lifecycle: [] }))).toBeUndefined();
    const keep = { id: "keep", prefix: "", enabled: true, noncurrent_days: 7 };
    const rot = { id: "rot", prefix: "", enabled: true, expire_days: 30 };
    const move = { prefix: "", enabled: true, transition_days: 10 };
    expect(layersLine(bucket({ lifecycle: [keep] }))).toBeUndefined();
    expect(layersLine(bucket({ lifecycle: [rot, move] }))).toMatch(/rot, #2/);
  });

  it("names qd-lake a layers bucket and every layers bucket's catalogs", () => {
    const qdLake = bucket({
      bucket: "qd-lake",
      internal: true,
      data: false,
      layers: true,
      catalogs: ["lake_qd_lake", "lake_maint_qd_lake", "gold_qd_lake"],
    });
    expect(layersLine(qdLake)).toBeDefined();
    expect(layersLine(qdLake)).not.toMatch(/RustFS does not apply lifecycle/);
    expect(catalogsLine(qdLake)).toMatch(/lake_qd_lake, lake_maint_qd_lake, gold_qd_lake/);
    expect(
      catalogsLine(
        bucket({ layers: true, catalogs: ["lake_datos_a", "lake_maint_datos_a", "gold_datos_a"] }),
      ),
    ).toMatch(/gold_datos_a/);
    expect(catalogsLine(bucket({}))).toBeUndefined();
  });
});

describe("a bucket's badge", () => {
  it("is in use for a data bucket, warns when asked for, muted otherwise", () => {
    expect(bucketTone(bucket({}))).toBe("ok");
    expect(bucketTone(bucket({ data: false, pending: true }))).toBe("warn");
    expect(bucketTone(bucket({ data: false }))).toBe("muted");
    expect(bucketTone(bucket({ data: false, internal: true, layers: true }))).toBe("muted");
  });
});
