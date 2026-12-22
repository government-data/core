import { describe, expect, it } from "vitest";
import {
  bucketRows,
  lifecycleLine,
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
      bucket({ bucket: "qd-lake", internal: true, data: false }),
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
});
