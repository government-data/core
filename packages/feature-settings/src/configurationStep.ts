import { createSignal } from "solid-js";
import { refusalText } from "./configurationApi";
import type { Notice } from "./common";

/** A step of the page: busy while it runs, its outcome as a notice. */
export function useStep(after?: () => void) {
  const [busy, setBusy] = createSignal(false);
  const [notice, setNotice] = createSignal<Notice>();
  const run = async (step: () => Promise<string | undefined>) => {
    setBusy(true);
    setNotice(undefined);
    try {
      const ok = await step();
      if (ok) setNotice({ kind: "ok", text: ok });
      after?.();
    } catch (e) {
      setNotice({ kind: "error", text: refusalText(e) });
    } finally {
      setBusy(false);
    }
  };
  return { busy, notice, setNotice, run };
}
