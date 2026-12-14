import { describe, expect, it } from "vitest";
import { outcomeCause, splitDetail } from "./outcomeDetail";

describe("an update outcome's detail", () => {
  it("is its cause alone when no container's lines follow", () => {
    expect(splitDetail("updated from 1.4.16 to 1.4.17")).toEqual({
      cause: "updated from 1.4.16 to 1.4.17",
      lines: "",
    });
  });

  it("keeps the failing containers' lines apart from the cause", () => {
    const detail =
      "could not apply: core: container core-postgres-1 exited (1). It went back to 1.4.16.\n\n" +
      "Last lines of core-postgres-1 (restarting):\nFATAL:  database files are incompatible\n\n" +
      "Last lines of lake-rustfs-gate-1 (running, unhealthy) on lake-1:\nrefused";
    const { cause, lines } = splitDetail(detail);
    expect(cause).toBe(
      "could not apply: core: container core-postgres-1 exited (1). It went back to 1.4.16.",
    );
    expect(lines.split("\n")[0]).toBe("Last lines of core-postgres-1 (restarting):");
    expect(lines.endsWith("on lake-1:\nrefused")).toBe(true);
  });
});

describe("an update outcome's cause in the page's language", () => {
  const es: Record<string, string> = {
    updated: "Se actualizó de {{from}} a {{to}}.",
    rolledBack: "{{reason}}. Volvió a {{version}} sobre la misma base de datos; no se perdió nada.",
    notApplied: "No se pudo aplicar: {{error}}",
    notAnswering: "La versión nueva no respondió: {{error}}",
    postponed:
      "Seguía habiendo trabajo en curso después de {{minutes}} min: se intentará más tarde.",
  };
  const t = (key: string, values: Record<string, string>) =>
    (es[key] ?? `[${key}]`).replace(/\{\{(\w+)\}\}/g, (_, name: string) => values[name] ?? "");

  it("translates the agent's known sentences, keeping versions as they are", () => {
    expect(outcomeCause("updated from 1.4.16 to 1.4.17", t)).toBe(
      "Se actualizó de 1.4.16 a 1.4.17.",
    );
    expect(outcomeCause("work was still running after 30 min: it is tried later", t)).toBe(
      "Seguía habiendo trabajo en curso después de 30 min: se intentará más tarde.",
    );
  });

  it("translates a known reason inside another, and keeps a free-form cause", () => {
    expect(
      outcomeCause(
        "could not apply: core: container core-postgres-1 exited (1). It went back to 1.4.16 on the same database; nothing was lost.",
        t,
      ),
    ).toBe(
      "No se pudo aplicar: core: container core-postgres-1 exited (1). Volvió a 1.4.16 sobre la misma base de datos; no se perdió nada.",
    );
  });

  it("translates the version that did not answer, inside a rollback", () => {
    expect(
      outcomeCause(
        "the new version did not answer: 1.4.0 answers, not 1.4.5. It went back to 1.4.12 on the same database; nothing was lost.",
        t,
      ),
    ).toBe(
      "La versión nueva no respondió: 1.4.0 answers, not 1.4.5. Volvió a 1.4.12 sobre la misma base de datos; no se perdió nada.",
    );
  });

  it("keeps what follows a known sentence (a note, the machines told)", () => {
    expect(outcomeCause("updated from 1.4.16 to 1.4.17. lake-1 was told", t)).toBe(
      "Se actualizó de 1.4.16 a 1.4.17. lake-1 was told",
    );
  });

  it("translates the lake's line that ends a cause", () => {
    const lake: Record<string, string> = {
      ...es,
      lakeKept: "Lago: la copia de {{machine}} quedó aparte y se reconectó.",
      lakeDumped: "Lago: volcado ({{why}}).",
    };
    const tl = (key: string, values: Record<string, string>) =>
      (lake[key] ?? `[${key}]`).replace(/\{\{(\w+)\}\}/g, (_, n: string) => values[n] ?? "");
    expect(
      outcomeCause(
        "updated from 1.4.1 to 1.4.2\nLake: the copy on lake-2 was kept apart during the update and reconnected after it; no dump was taken.",
        tl,
      ),
    ).toBe("Se actualizó de 1.4.1 a 1.4.2. Lago: la copia de lake-2 quedó aparte y se reconectó.");
    expect(
      outcomeCause(
        "could not apply: x. It went back to 1.4.1 on the same database; nothing was lost.\nLake: dumped on the machine holding it before the update (no copy).",
        tl,
      ),
    ).toBe(
      "No se pudo aplicar: x. Volvió a 1.4.1 sobre la misma base de datos; no se perdió nada. Lago: volcado (no copy).",
    );
  });

  it("leaves an unknown text as the agent wrote it", () => {
    expect(outcomeCause("something new happened", t)).toBe("something new happened");
  });
});
