import { describe, expect, it } from "vitest";
import type { ReleaseOrigin } from "./api";
import { movedText, originNotice, originText } from "./originText";

const brief = (bucket: string) => ({
  bucket,
  region: "us-east-1",
  registry: "1.dkr.ecr.us-east-1.amazonaws.com",
  index_key: "0123456789abcdef",
});

describe("originText", () => {
  it("names the origin by bucket, region and registry, and a move by how", () => {
    const o: ReleaseOrigin = {
      current: brief("gd-releases"),
      moved: {
        at: "2026-12-10T10:00:00Z",
        how: "announced",
        from: brief("qd-releases"),
        fingerprint: "f",
      },
      pending: null,
      failed: null,
    };
    expect(originText(o.current)).toContain("gd-releases");
    expect(originText(o.current)).toContain("us-east-1");
    expect(movedText(o)).toContain("qd-releases");
    expect(movedText(o)).toContain("anuncio firmado");
    expect(movedText({ ...o, moved: null })).toBe("");
    expect(originNotice(o)).toBeNull();
    expect(originNotice(null)).toBeNull();
  });

  it("warns of a failed move and informs of a pending one", () => {
    const move = {
      to: brief("gd-releases"),
      at: "2026-12-10T10:00:00Z",
      note: "nueva cuenta",
      reason: "403",
      fingerprint: "f",
    };
    const o: ReleaseOrigin = {
      current: brief("qd-releases"),
      moved: null,
      pending: move,
      failed: null,
    };
    const pending = originNotice(o)!;
    expect(pending.tone).toBe("info");
    expect(pending.text).toContain("gd-releases");
    expect(pending.text).toContain("nueva cuenta");
    const failed = originNotice({ ...o, failed: move })!;
    expect(failed.tone).toBe("warn");
    expect(failed.text).toContain("403");
    expect(failed.text).toContain("qd origin check --announced");
  });
});
