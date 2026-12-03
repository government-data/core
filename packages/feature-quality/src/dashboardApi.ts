/** A dataset's dashboard (decision 0031) as the API serves it: its charts and one's rows for a cut. */

import { api, done } from "./apiCore";

/** A dataset's dashboard (decision 0031): its charts, and one's rows for a cut. */
export const chartsApi = {
  list: (dataset: string) =>
    done(api.GET("/quality/datasets/{dataset}/charts", { params: { path: { dataset } } })),
  rows: (dataset: string, chart: string, cut?: string) =>
    done(
      api.GET("/quality/datasets/{dataset}/charts/{chart}", {
        params: { path: { dataset, chart }, query: { cut } },
      }),
    ),
};
