import { describe, expect, it } from "vitest";
import { envNameParts } from "./envNames";

describe("envNameParts", () => {
  it("marks every environment variable name as code", () => {
    expect(
      envNameParts("Fijar SETTINGS_ENCRYPTION_KEY o montar SETTINGS_KEY_FILE en un volumen."),
    ).toEqual([
      { text: "Fijar ", code: false },
      { text: "SETTINGS_ENCRYPTION_KEY", code: true },
      { text: " o montar ", code: false },
      { text: "SETTINGS_KEY_FILE", code: true },
      { text: " en un volumen.", code: false },
    ]);
  });

  it("leaves plain words and single capitals alone", () => {
    expect(envNameParts("LDAP y SMTP sin cambios.")).toEqual([
      { text: "LDAP y SMTP sin cambios.", code: false },
    ]);
  });

  it("joins back to the same text", () => {
    const text = "A_B al inicio, al final C_D_E";
    expect(
      envNameParts(text)
        .map((p) => p.text)
        .join(""),
    ).toBe(text);
  });
});
