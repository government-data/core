/**
 * A dataset's remediation queues' SLAs (decision 0059) as the API serves
 * them: read by whoever sees its results, replaced whole by whoever may edit
 * its rules (decision 0103: they are set on the dataset's page in Rules).
 */

import { type components } from "@knime-orchestador/api-client";
import { api, csrf, done } from "./apiCore";

export type SlasOut = components["schemas"]["SlasOut"];
export type SlasBody = components["schemas"]["SlasBody"];

export const slasApi = {
  read: (dataset: string) =>
    done(api.GET("/quality/datasets/{dataset}/queues/slas", { params: { path: { dataset } } })),
  replace: (dataset: string, body: SlasBody) =>
    done(
      api.PUT("/quality/datasets/{dataset}/queues/slas", {
        params: { path: { dataset } },
        body,
        headers: csrf(),
      }),
    ),
};
