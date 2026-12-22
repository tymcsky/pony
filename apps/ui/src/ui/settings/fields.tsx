import { type ReactNode, useEffect, useId, useState } from "react";
import type { Effort } from "../../api";
import { useSetting, useValues } from "../../settingsStore";
import { useProject, useStore } from "../../store";
import { EFFORTS } from "../Composer";

export function Section({ title, hint, children }: { title: string; hint?: ReactNode; children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <h3 id={id}>{title}</h3>
      {hint && <p className="section-hint">{hint}</p>}
      {children}
    </section>
  );
}

/** One setting: what it is on the left, and the control on the right. */
export function Row({ label, hint, wide, children }: { label: string; hint?: ReactNode; wide?: boolean; children: (id: string) => ReactNode }) {
  const id = useId();
  return (
    <div className={`setting ${wide ? "wide" : ""}`}>
      <div>
        <label htmlFor={id}>{label}</label>
        {hint && <p>{hint}</p>}
      </div>
      <div className="setting-control">{children(id)}</div>
    </div>
  );
}

export function Toggle({ id, label, value, onChange }: { id?: string; label?: string; value: boolean; onChange: (value: boolean) => void }) {
  return (
    <button type="button" id={id} role="switch" className="switch" aria-label={label} aria-checked={value} onClick={() => onChange(!value)} />
  );
}

export type Options = readonly (readonly [string, string])[];
export function Select({ id, label, value, options, onChange }: { id?: string; label?: string; value: string; options: Options; onChange: (value: string) => void }) {
  const known = options.some(([option]) => option === value);
  return (
    <select id={id} aria-label={label} value={value} onChange={(event) => onChange(event.target.value)}>
      {!known && <option value={value}>{value}</option>}
      {options.map(([option, name]) => (
        <option key={option} value={option}>
          {name}
        </option>
      ))}
    </select>
  );
}

/** A text that counts when the user leaves the field, so that no half of it is ever saved. */
export function TextField({
  value,
  onSave,
  number,
  ...rest
}: { id?: string; value: string; onSave: (value: string) => unknown; number?: boolean; placeholder?: string; "aria-label"?: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  const save = async () => {
    // What cannot be saved does not stay there as if it was.
    if (text.trim() !== value && (await onSave(text.trim())) === false) setText(value);
  };
  return (
    <input
      {...rest}
      className={number ? "number" : ""}
      inputMode={number ? "decimal" : undefined}
      spellCheck={false}
      value={text}
      onChange={(event) => setText(event.target.value)}
      onBlur={() => void save()}
      onKeyDown={(event) => {
        if (event.key === "Enter") void save();
        if (event.key === "Escape" && text !== value) {
          event.stopPropagation();
          setText(value);
        }
      }}
    />
  );
}

/** A list with one entry in each line. */
export function LinesField({ id, value, onSave, placeholder }: { id: string; value: string[]; onSave: (value: string[] | null) => unknown; placeholder?: string }) {
  const saved = value.join("\n");
  const [text, setText] = useState(saved);
  useEffect(() => setText(saved), [saved]);
  const lines = text.split("\n").map((line) => line.trim()).filter(Boolean);
  const save = async () => {
    if (lines.join("\n") !== saved && (await onSave(lines.length > 0 ? lines : null)) === false) setText(saved);
  };
  return (
    <textarea
      id={id}
      className="lines"
      rows={Math.max(text.split("\n").length, 2)}
      spellCheck={false}
      placeholder={placeholder}
      value={text}
      onChange={(event) => setText(event.target.value)}
      onBlur={() => void save()}
    />
  );
}

// The same for settings that are in the file.
interface Known {
  path: string[];
  label: string;
  hint?: ReactNode;
}

export function SwitchSetting({ path, normal, ...row }: Known & { normal: boolean }) {
  const [value, put] = useSetting(...path);
  return <Row {...row}>{(id) => <Toggle id={id} value={value ?? normal} onChange={(next) => void put(next === normal ? null : next)} />}</Row>;
}

export function TextSetting({ path, placeholder, wide, ...row }: Known & { placeholder?: string; wide?: boolean }) {
  const [value, put] = useSetting(...path);
  return (
    <Row wide={wide} {...row}>
      {(id) => <TextField id={id} value={value ?? ""} placeholder={placeholder} onSave={put} />}
    </Row>
  );
}

export function NumberSetting({ path, placeholder, whole, ...row }: Known & { placeholder?: string; whole?: boolean }) {
  const [value, put] = useSetting(...path);
  return (
    <Row {...row}>
      {(id) => (
        <NumberField id={id} whole={whole} placeholder={placeholder} value={value} onSave={put} />
      )}
    </Row>
  );
}

function NumberField({ id, value, whole, placeholder, onSave }: { id: string; value?: number; whole?: boolean; placeholder?: string; onSave: (value: number | null) => Promise<boolean> }) {
  const [wrong, setWrong] = useState(false);
  return (
    <>
      <TextField
        id={id}
        number
        placeholder={placeholder}
        value={String(value ?? "")}
        onSave={(text) => {
          // Some keyboards have a comma there.
          const next = Number(text.replace(",", "."));
          const isWrong = !Number.isFinite(next) || next < 0 || (!!whole && !Number.isInteger(next));
          setWrong(isWrong);
          return isWrong ? false : onSave(text ? next : null);
        }}
      />
      {wrong && <small className="wrong">This takes a {whole ? "whole " : ""}number.</small>}
    </>
  );
}

export function ListSetting({ path, placeholder, ...row }: Known & { placeholder?: string }) {
  const [value, put] = useSetting(...path);
  return (
    <Row wide {...row}>
      {(id) => <LinesField id={id} value={value ?? []} placeholder={placeholder} onSave={put} />}
    </Row>
  );
}

const MORE = "\0more";
/** The models that Pony knows, or any other name. An empty value stands for the default. */
export function ModelSelect({ id, value, normal, onChange }: { id?: string; value: string; normal: string; onChange: (value: string) => unknown }) {
  const values = useValues();
  const folder = useProject();
  const project = useStore((state) => (folder ? state.projects[folder] : undefined));
  const [writing, setWriting] = useState(false);
  const own = Object.keys(values.models ?? {});
  const others = (project?.models ?? []).filter(({ id }) => !own.includes(id));
  if (writing) {
    return (
      <input
        id={id}
        autoFocus
        aria-label="Name of the model"
        placeholder="Name of the model"
        spellCheck={false}
        onBlur={(event) => {
          setWriting(false);
          if (event.target.value.trim()) onChange(event.target.value.trim());
        }}
        onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()}
      />
    );
  }
  const options: [string, string][] = [
    ["", normal],
    ...own.map((name): [string, string] => [name, name]),
    ...others.map(({ id, name }): [string, string] => [id, name]),
    [MORE, "Another one…"],
  ];
  return <Select id={id} value={value} options={options} onChange={(next) => (next === MORE ? setWriting(true) : onChange(next))} />;
}

export const effortOptions = (normal: string): Options => [["", normal], ...(Object.entries(EFFORTS) as [Effort, string][])];

/** A button that asks first if there is a question. */
export function Confirm({ question, yes, onConfirm, children, className = "", disabled }: { question: string | null; yes: string; onConfirm: () => void; children: ReactNode; className?: string; disabled?: boolean }) {
  const [asking, setAsking] = useState(false);
  if (!asking) {
    return (
      <button type="button" className={className} disabled={disabled} onClick={() => (question ? setAsking(true) : onConfirm())}>
        {children}
      </button>
    );
  }
  return (
    <span className="confirm" role="group" aria-label={question ?? ""}>
      <span>{question}</span>
      <button
        type="button"
        className="danger"
        autoFocus
        onClick={() => {
          setAsking(false);
          onConfirm();
        }}
      >
        {yes}
      </button>
      <button type="button" onClick={() => setAsking(false)}>
        Cancel
      </button>
    </span>
  );
}

/** What was found out after a click, or why it did not work. */
export type Found = { text: string; bad?: boolean } | null;
export function Result({ found }: { found: Found }) {
  return found && <p className={`result ${found.bad ? "bad" : ""}`} role="status">{found.text}</p>;
}
