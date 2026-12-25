/**
 * Form pieces of the Version Control / Build, Execution, Deployment / Tools
 * pages: bound checkboxes, "[x] Limit … to: [N] unit" rows,
 * two-column grids, string lists and editable two-column tables.
 */
import { useId, type ReactNode } from "react";
import clsx from "clsx";
import { Checkbox } from "@/ui";
import { NumberInput, Row, SearchLabel, Toggle } from "../components/Form";
import { useLabelMatch, useSetting } from "../components/context";
import { type Scope } from "../model/staging";
import styles from "./Workflow.module.css";

export function BoundToggle({
  k,
  label,
  hint,
  disabled,
  scope,
}: {
  k: string;
  label: string;
  hint?: ReactNode;
  disabled?: boolean;
  scope?: Scope;
}) {
  const [value, set] = useSetting<boolean>(k, scope);
  return <Toggle label={label} checked={!!value} onChange={set} hint={hint} disabled={disabled} />;
}

export function Indented({ children }: { children: ReactNode }) {
  return <div className={styles.indented}>{children}</div>;
}

/** IDEA's two-column checkbox grid. */
export function Grid({ left, right }: { left: ReactNode; right: ReactNode }) {
  return (
    <div className={styles.grid}>
      <div className={styles.column}>{left}</div>
      <div className={styles.column}>{right}</div>
    </div>
  );
}

/** `[x] Limit history to: [1000] rows` — a checkbox enabling a number. */
export function ToggleNumber({
  toggleKey,
  numberKey,
  label,
  unit,
  min,
  max,
  hint,
  disableWhenOff,
}: {
  toggleKey: string;
  numberKey: string;
  label: string;
  unit?: string;
  min: number;
  max: number;
  hint?: ReactNode;
  disableWhenOff?: boolean;
}) {
  const [on, setOn] = useSetting<boolean>(toggleKey);
  const [n, setN] = useSetting<number>(numberKey);
  const matched = useLabelMatch(label);
  return (
    <div className={clsx(styles.inlineRow, matched && styles.matched)} data-search-match={matched || undefined}>
      <Checkbox
        checked={!!on}
        onChange={setOn}
        label={
          <>
            <SearchLabel text={label} />:
          </>
        }
      />
      <NumberInput
        value={n}
        onChange={setN}
        min={min}
        max={max}
        integer
        disabled={disableWhenOff && !on}
        aria-label={label}
      />
      {unit && <span className={clsx(styles.unit, !on && styles.disabled)}>{unit}</span>}
      {hint && <span className={styles.inlineHint}>{hint}</span>}
    </div>
  );
}

interface RadioChoice<V extends string> {
  value: V;
  label: string;
}

/** `Label:  (•) A  ( ) B  ( ) C` bound to a key. */
export function RadioRow<V extends string>({
  k,
  label,
  choices,
  hint,
  scope,
}: {
  k: string;
  label: string;
  choices: readonly RadioChoice<V>[];
  hint?: ReactNode;
  scope?: Scope;
}) {
  const [value, set] = useSetting<V>(k, scope);
  const name = useId();
  return (
    <Row label={label} hint={hint}>
      <div className={styles.radios} role="radiogroup" aria-label={label}>
        {choices.map((c) => (
          <label key={c.value} className={styles.radio}>
            <input type="radio" name={name} checked={value === c.value} onChange={() => set(c.value)} />
            <SearchLabel text={c.label} />
          </label>
        ))}
      </div>
    </Row>
  );
}
