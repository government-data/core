/**
 * A cut extracted now (`POST /quality/datasets/{dataset}/cuts`): today's
 * cut, blocked or replaced as asked; what came of it said in a toast.
 * _Run now_ in the explorer and a test refused for want of a cut both ask
 * through it.
 */

import { cutsApi } from "./api";
import { t } from "./i18n";
import { notify, warn } from "./Notify";

export async function runCut(dataset: string, rerun: "block" | "replace"): Promise<void> {
  try {
    const out = await cutsApi.run(dataset, rerun);
    notify(t(`quality:cuts.run.${out.outcome}`, { cut: out.cut }));
  } catch (err) {
    const body = (err as { body?: { outcome?: string; cut?: string; error?: string } }).body;
    if (body?.outcome === "blocked") warn(t("quality:cuts.run.blocked", { cut: body.cut ?? "" }));
    else if (body?.error === "no_source") warn(t("quality:cuts.run.noSource"));
    else notify(t("quality:common.saveError"), true);
  }
}
