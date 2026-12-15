import { Show, type Component } from "solid-js";
import type { ReleaseOrigin } from "./api";
import { tr } from "./i18n";
import { movedText, originNotice, originText } from "./originText";

/** The notice on the Updates page of a move of the release origin (sdk
 * decision 0032): failed (the current origin kept, `qd origin check --announced` on the
 * server) or announced and not taken yet; nothing otherwise. */
export const OriginNotice: Component<{ origin: ReleaseOrigin | null | undefined }> = (props) => (
  <Show when={originNotice(props.origin)}>
    {(n) => <div class={`kn-notice kn-notice--${n().tone}`}>{n().text}</div>}
  </Show>
);

/** The origin's row of the Updates page's facts: where versions come from
 * and the last move; nothing from an agent that predates it. */
export const OriginRow: Component<{ origin: ReleaseOrigin | null | undefined }> = (props) => (
  <Show when={props.origin}>
    {(o) => (
      <>
        <dt>{tr("platform:updates.origin")}</dt>
        <dd>
          {originText(o().current)}
          <Show when={o().moved}>
            <br />
            <small>{movedText(o())}</small>
          </Show>
        </dd>
      </>
    )}
  </Show>
);
