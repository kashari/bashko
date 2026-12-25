/** A choice among a few options shown at once: radio buttons, a segmented control or a checkbox list. */
import { useId, useRef, type KeyboardEvent } from "react";
import clsx from "clsx";
import { useGivenTx } from "@/platform/i18n";
import { Radio } from "./Checkbox";
import { Icon, type IconName } from "./icons";
import { tooltipAttrs } from "./Tooltip";
import styles from "./ChoiceGroup.module.css";

export interface ChoiceOption<V extends string = string> {
  value: V;
  /** Translated unless a `VerbatimTextContext` says the text is shown as written. */
  label: string;
  /** A hint: under the label of a radio button or checkbox, the tooltip of a segment. */
  detail?: string;
  icon?: IconName | (string & {});
  disabled?: boolean;
}

interface ChoiceGroupProps<V extends string> {
  options: readonly ChoiceOption<V>[];
  disabled?: boolean;
  className?: string;
  "aria-label"?: string;
}

interface RadioGroupProps<V extends string> extends ChoiceGroupProps<V> {
  value: V | null;
  onChange: (value: V) => void;
  /** In a wrapping row instead of one option per line. */
  inline?: boolean;
}

interface SegmentedControlProps<V extends string> extends ChoiceGroupProps<V> {
  value: V | null;
  onChange: (value: V) => void;
}

function OptionLabel({ option }: { option: ChoiceOption }) {
  const tx = useGivenTx();
  return (
    <span className={styles.label}>
      {option.icon && <Icon name={option.icon} />}
      <span className={styles.text}>{tx(option.label)}</span>
    </span>
  );
}

/** Radio buttons, one per option; the arrow keys move between them. */
export function RadioGroup<V extends string>({
  value,
  options,
  onChange,
  inline,
  disabled,
  className,
  ...aria
}: RadioGroupProps<V>) {
  const name = useId();
  const tx = useGivenTx();
  return (
    <div
      role="radiogroup"
      aria-label={tx(aria["aria-label"])}
      className={clsx(styles.group, inline && styles.inline, className)}
    >
      {options.map((o, i) => (
        <div key={o.value} className={styles.choice}>
          <Radio
            name={name}
            checked={o.value === value}
            disabled={disabled || o.disabled}
            label={<OptionLabel option={o} />}
            aria-describedby={o.detail ? `${name}-${i}` : undefined}
            onChange={() => onChange(o.value)}
          />
          {o.detail && (
            <div id={`${name}-${i}`} className={styles.detail}>
              {tx(o.detail)}
            </div>
          )}
        </div>
      ))}
    </div>
  );
}

/**
 * Adjoining toggle buttons, one per option (IDEA's segmented button): one Tab stop, the arrow
 * keys, Home and End select the next option.
 */
export function SegmentedControl<V extends string>({
  value,
  options,
  onChange,
  disabled,
  className,
  ...aria
}: SegmentedControlProps<V>) {
  const tx = useGivenTx();
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const enabled = options.flatMap((o, i) => (disabled || o.disabled ? [] : [i]));
  const selected = options.findIndex((o) => o.value === value);
  const tabStop = enabled.includes(selected) ? selected : enabled[0];
  const onKeyDown = (e: KeyboardEvent, from: number) => {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    const at = enabled.indexOf(from);
    const to =
      e.key === "Home"
        ? enabled[0]
        : e.key === "End"
          ? enabled[enabled.length - 1]
          : step && at >= 0
            ? enabled[(at + step + enabled.length) % enabled.length]
            : undefined;
    if (to === undefined) return;
    e.preventDefault();
    buttons.current[to]?.focus();
    if (to !== selected) onChange(options[to]!.value);
  };
  return (
    <div role="radiogroup" aria-label={tx(aria["aria-label"])} className={clsx(styles.segmented, className)}>
      {options.map((o, i) => {
        const on = i === selected;
        return (
          <button
            key={o.value}
            ref={(el) => {
              buttons.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={on}
            tabIndex={i === tabStop ? 0 : -1}
            disabled={disabled || o.disabled}
            className={clsx(styles.segment, on && styles.selected)}
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKeyDown(e, i)}
            {...tooltipAttrs(o.detail && tx(o.detail), undefined, true)}
          >
            <OptionLabel option={o} />
          </button>
        );
      })}
    </div>
  );
}
