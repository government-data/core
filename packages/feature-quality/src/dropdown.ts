/** Where a dropdown's list goes (`Dropdown`): under the button, or over it when there is more room above. */
export function placement(
  button: { top: number; bottom: number; left: number; width: number },
  viewport: number,
): { left: number; width: number; top?: number; bottom?: number; maxHeight: number } {
  const below = viewport - button.bottom - 8;
  const above = button.top - 8;
  const cap = 320;
  const base = { left: button.left, width: button.width };
  return below >= Math.min(cap, 160) || below >= above
    ? { ...base, top: button.bottom + 2, maxHeight: Math.min(cap, below) }
    : { ...base, bottom: viewport - button.top + 2, maxHeight: Math.min(cap, above) };
}
