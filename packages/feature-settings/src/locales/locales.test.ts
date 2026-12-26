import { describe, expect, it } from "vitest";
import { flatKeys } from "@knime-orchestador/i18n";
import en from "./en.json";
import es from "./es.json";

type Tree = { [k: string]: string | Tree };

/** Texts that write a count before a noun that changes with it, without _one/_other forms. */
function bareCounts(tree: Tree, nouns: RegExp, at = ""): string[] {
  return Object.entries(tree).flatMap(([k, v]) => {
    const path = at ? `${at}.${k}` : k;
    if (typeof v !== "string") return bareCounts(v, nouns, path);
    return !/_(one|other)$/.test(k) && nouns.test(v) ? [path] : [];
  });
}

const NOUNS_ES =
  /\{\{\s*\w+\s*\}\}\s+(registros|filas|archivos|carpetas|columnas|campos|reglas|días|horas|minutos|segundos|objetos|cuentas|ejecuciones|tareas|intentos|máquinas|discos|caracteres|eventos|avisos|usuarios|grupos|políticas)\b/;
const NOUNS_EN =
  /\{\{\s*\w+\s*\}\}\s+(records|rows|files|folders|columns|fields|rules|days|hours|minutes|seconds|objects|accounts|runs|tasks|attempts|machines|drives|characters|events|notices|users|groups|policies)\b/;

describe("settings texts", () => {
  it("Spanish and English have the same keys", () => {
    expect(flatKeys(en).sort()).toEqual(flatKeys(es).sort());
  });

  it("give a count before a noun its singular and plural forms", () => {
    expect(bareCounts(es as Tree, NOUNS_ES)).toEqual([]);
    expect(bareCounts(en as Tree, NOUNS_EN)).toEqual([]);
  });
});
