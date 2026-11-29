import { createSignal } from "solid-js";
import { format, type SqlLanguage } from "sql-formatter";

/**
 * How the console writes for an engine its statements run on (decision
 * 0090, ruling 118): the formatter's dialect, the first statement and a
 * namespace's listing. Trino is the one today; another engine is one more
 * entry.
 */
interface Dialect {
  language: SqlLanguage;
  /** What the console starts with: the lake's tables. */
  first: string;
  /** A namespace's tables, given its name as a quoted literal. */
  tables: (literal: string) => string;
}

const DIALECTS: Record<string, Dialect> = {
  trino: {
    language: "trino",
    first:
      "SELECT table_schema, table_name FROM lake.information_schema.tables WHERE table_schema <> 'information_schema' ORDER BY 1, 2",
    tables: (literal) =>
      `SELECT table_name FROM lake.information_schema.tables WHERE table_schema = ${literal} ORDER BY 1`,
  },
};

/** The engine the console's statements run on, once the API has said it. */
const [engine, setEngine] = createSignal<string>();
export { engine, setEngine };

const dialect = (): Dialect | undefined => {
  const e = engine();
  return e !== undefined && Object.hasOwn(DIALECTS, e) ? DIALECTS[e] : undefined;
};

/** A statement laid out as its engine reads it; `undefined` if it cannot be read or the engine is not known. */
export function formatted(text: string): string | undefined {
  const d = dialect();
  if (!d) return undefined;
  try {
    return format(text, { language: d.language, keywordCase: "upper", tabWidth: 2 });
  } catch {
    return undefined;
  }
}

/** A lake table's records, as the console first asks them. */
export function tableQuery(namespace: string, table: string): string {
  const q = (n: string) => `"${n.replace(/"/g, '""')}"`;
  const plain = `SELECT * FROM lake.${q(namespace)}.${q(table)} LIMIT 100`;
  return formatted(plain) ?? plain;
}

/** A lake namespace's tables, as the console first asks them; `undefined` while the engine is not known. */
export function schemaQuery(namespace: string): string | undefined {
  const d = dialect();
  if (!d) return undefined;
  const plain = d.tables(`'${namespace.replace(/'/g, "''")}'`);
  return formatted(plain) ?? plain;
}

/** What the console starts with; `undefined` while the engine is not known. */
export function firstStatement(): string | undefined {
  const d = dialect();
  return d && (formatted(d.first) ?? d.first);
}
