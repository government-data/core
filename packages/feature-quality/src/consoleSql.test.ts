import { afterEach, describe, expect, it } from "vitest";
import { firstStatement, formatted, schemaQuery, setEngine, tableQuery } from "./consoleSql";

afterEach(() => setEngine(undefined));

describe("the console's statements", () => {
  it("are laid out as Trino reads them", () => {
    setEngine("trino");
    expect(formatted("select a,b from lake.x.y where a=1 limit 5")).toBe(
      "SELECT\n  a,\n  b\nFROM\n  lake.x.y\nWHERE\n  a = 1\nLIMIT\n  5",
    );
  });

  it("propose a lake table's records, its names quoted", () => {
    setEngine("trino");
    expect(tableQuery("loans_bronze", 'we"ird')).toBe(
      'SELECT\n  *\nFROM\n  lake."loans_bronze"."we""ird"\nLIMIT\n  100',
    );
  });

  it("propose a lake namespace's tables from Trino's listing, its name quoted", () => {
    setEngine("trino");
    const q = schemaQuery("o'brien_bronze");
    expect(q).toContain("lake.information_schema.tables");
    expect(q).toContain("table_schema = 'o''brien_bronze'");
    expect(firstStatement()).toContain("lake.information_schema.tables");
  });

  it("format nothing and propose no listing for an engine they do not know", () => {
    for (const e of [undefined, "other", "constructor"]) {
      setEngine(e);
      expect(formatted("select 1")).toBeUndefined();
      expect(schemaQuery("x")).toBeUndefined();
      expect(firstStatement()).toBeUndefined();
      expect(tableQuery("a", "b")).toBe('SELECT * FROM lake."a"."b" LIMIT 100');
    }
  });
});
