import { createEffect, createSignal, For, onCleanup, Show, type Component } from "solid-js";
import { Portal } from "solid-js/web";
import { placement } from "./dropdown";

let made = 0;

export interface DropdownOption {
  value: string;
  label: string;
}

/** A key on the open list: the arrows, Home and End move; Enter or Space
 * chooses; Escape closes it alone (the dialog it is in stays open); Tab
 * closes it. */
function listKey(
  e: KeyboardEvent,
  last: number,
  active: number,
  to: { move: (i: number) => void; choose: (i: number) => void; close: () => void },
) {
  const moves: Record<string, number> = {
    ArrowDown: Math.min(last, active + 1),
    ArrowUp: Math.max(0, active - 1),
    Home: 0,
    End: last,
  };
  if (e.key in moves) {
    e.preventDefault();
    to.move(moves[e.key]!);
  } else if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    to.choose(active);
  } else if (e.key === "Escape") {
    e.preventDefault();
    e.stopPropagation();
    to.close();
  } else if (e.key === "Tab") {
    to.close();
  }
}

/** The list, in a portal at `at`. */
const Options: Component<{
  ref: (el: HTMLUListElement) => void;
  id: string;
  label?: string;
  at: ReturnType<typeof placement>;
  options: DropdownOption[];
  value: string;
  active: number;
  onActive: (i: number) => void;
  onChoose: (i: number) => void;
  onKeyDown: (e: KeyboardEvent) => void;
}> = (props) => (
  <Portal>
    <ul
      ref={props.ref}
      class="qd-dropdown__list"
      role="listbox"
      tabIndex={-1}
      aria-label={props.label}
      aria-activedescendant={`${props.id}-${props.active}`}
      style={{
        left: `${props.at.left}px`,
        "min-width": `${props.at.width}px`,
        top: props.at.top === undefined ? undefined : `${props.at.top}px`,
        bottom: props.at.bottom === undefined ? undefined : `${props.at.bottom}px`,
        "max-height": `${props.at.maxHeight}px`,
      }}
      onKeyDown={(e) => props.onKeyDown(e)}
    >
      <For each={props.options}>
        {(o, i) => (
          <li
            id={`${props.id}-${i()}`}
            role="option"
            aria-selected={o.value === props.value}
            classList={{ "qd-dropdown__active": i() === props.active }}
            onPointerEnter={() => props.onActive(i())}
            onClick={() => props.onChoose(i())}
          >
            {o.label}
          </li>
        )}
      </For>
    </ul>
  </Portal>
);

/**
 * A select whose list is drawn over the page (a portal), so a dialog's
 * edges or scrolling never cut it: under its button, or over it when
 * there is more room above. Opened by click or the arrows; the arrows move,
 * Enter chooses, Escape closes it alone (not the dialog), and a click
 * outside, a scroll or a resize close it. Disabled with the fieldset it is
 * in, as a select.
 */
export const Dropdown: Component<{
  value: string;
  options: DropdownOption[];
  onChange: (value: string) => void;
  /** Shown while no option is chosen. */
  placeholder?: string;
  label?: string;
}> = (props) => {
  const id = `qd-dropdown-${++made}`;
  let button: HTMLButtonElement | undefined;
  let list: HTMLUListElement | undefined;
  const [open, setOpen] = createSignal(false);
  const [active, setActive] = createSignal(0);
  const [at, setAt] = createSignal<ReturnType<typeof placement>>();
  const current = () => props.options.find((o) => o.value === props.value);
  const show = () => {
    if (!button || button.disabled) return;
    setAt(placement(button.getBoundingClientRect(), window.innerHeight));
    setActive(
      Math.max(
        0,
        props.options.findIndex((o) => o.value === props.value),
      ),
    );
    setOpen(true);
  };
  const close = (refocus = true) => {
    setOpen(false);
    if (refocus) button?.focus();
  };
  const choose = (i: number) => {
    const o = props.options[i];
    if (o) props.onChange(o.value);
    close();
  };
  createEffect(() => {
    if (!open()) return;
    const outside = (e: PointerEvent) => {
      const target = e.target as Node;
      if (!list?.contains(target) && !button?.contains(target)) close(false);
    };
    const away = (e: Event) => {
      if (!list?.contains(e.target as Node)) close(false);
    };
    document.addEventListener("pointerdown", outside, true);
    window.addEventListener("scroll", away, true);
    window.addEventListener("resize", away);
    queueMicrotask(() => list?.focus());
    onCleanup(() => {
      document.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("scroll", away, true);
      window.removeEventListener("resize", away);
    });
  });
  createEffect(() => {
    if (open()) list?.children[active()]?.scrollIntoView({ block: "nearest" });
  });
  const onListKey = (e: KeyboardEvent) =>
    listKey(e, props.options.length - 1, active(), {
      move: setActive,
      choose,
      close,
    });
  return (
    <>
      <button
        ref={button}
        type="button"
        class="qd-dropdown"
        aria-haspopup="listbox"
        aria-expanded={open()}
        aria-label={props.label}
        onClick={() => (open() ? close() : show())}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            show();
          }
        }}
      >
        <span classList={{ "qd-hint": !current() }}>
          {current()?.label ?? props.placeholder ?? ""}
        </span>
        <span class="qd-dropdown__caret" aria-hidden="true">
          ▾
        </span>
      </button>
      <Show when={open() && at()}>
        {(p) => (
          <Options
            ref={(el) => (list = el)}
            id={id}
            label={props.label}
            at={p()}
            options={props.options}
            value={props.value}
            active={active()}
            onActive={setActive}
            onChoose={choose}
            onKeyDown={onListKey}
          />
        )}
      </Show>
    </>
  );
};
