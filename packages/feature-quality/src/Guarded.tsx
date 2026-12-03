import type { Component } from "solid-js";
import { Dynamic } from "solid-js/web";
import { Allowed } from "@knime-orchestador/feature-kit/ui";

/**
 * `page` for whoever `allowed` says (`undefined` while not known yet); the
 * others see a refusal. Loaded with the page, so the feature's index stays
 * without JSX.
 */
export function guarded(allowed: () => boolean | undefined, page: Component): Component {
  return (props) => (
    <Allowed allowed={allowed}>
      <Dynamic component={page} {...props} />
    </Allowed>
  );
}
