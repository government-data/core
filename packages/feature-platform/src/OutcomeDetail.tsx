import { Show, type Component } from "solid-js";
import { splitDetail } from "./outcomeDetail";
import { tr } from "./i18n";

/** An update outcome's cause, and its failing containers' last lines folded below it. */
export const OutcomeDetail: Component<{ detail: string }> = (props) => {
  const parts = () => splitDetail(props.detail);
  return (
    <>
      <span class="kn-outcome__cause">{parts().cause}</span>
      <Show when={parts().lines}>
        <details class="kn-outcome__lines">
          <summary>{tr("platform:updates.containerLines")}</summary>
          <pre class="kn-log">{parts().lines}</pre>
        </details>
      </Show>
    </>
  );
};
