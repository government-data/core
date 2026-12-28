/** A text split around the environment variable names it quotes
 * (`SETTINGS_ENCRYPTION_KEY`, …), so a page can show those as code. */
export type TextPart = { text: string; code: boolean };

const ENV_NAME = /\b([A-Z][A-Z0-9]*(?:_[A-Z0-9]+)+)\b/;

export function envNameParts(text: string): TextPart[] {
  return text
    .split(new RegExp(ENV_NAME.source, "g"))
    .map((part, i) => ({ text: part, code: i % 2 === 1 }))
    .filter((part) => part.text !== "");
}
