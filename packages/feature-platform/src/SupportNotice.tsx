import { Show, type Component } from "solid-js";
import type { UpdateSupport } from "./api";
import { supportAdvice, supportText } from "./supportText";

/** The notice on the Updates page when the installed version was withdrawn
 * or lost its support (sdk decision 0029); nothing otherwise. */
export const SupportNotice: Component<{ support: UpdateSupport | null | undefined }> = (props) => (
  <Show when={props.support?.status !== "supported" && props.support}>
    {(s) => (
      <div class={`kn-notice ${s().status === "withdrawn" ? "kn-notice--bad" : "kn-notice--warn"}`}>
        {supportText(s())} {supportAdvice(s())}
      </div>
    )}
  </Show>
);
