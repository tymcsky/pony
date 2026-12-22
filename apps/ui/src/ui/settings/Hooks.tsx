import { Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import type { Table } from "../../settings";
import { useSetting } from "../../settingsStore";
import { IconButton } from "../parts";
import { Confirm, type Found, Result, Row, Section, Select } from "./fields";

const EVENTS = {
  session_start: ["When a session starts", "Pony reads what the command prints."],
  before_prompt: ["Before a message goes to the model", "Pony reads what the command prints. Exit code 2 holds the message back."],
  before_tool: ["Before a tool call", "Exit code 2 prevents the call."],
  after_tool: ["After a tool call", "With exit code 2, Pony reads what the command says."],
  needs_approval: ["When Pony waits for your approval", ""],
  turn_end: ["When Pony is done", "With exit code 2, Pony goes on with what the command says."],
} as const;
const nameOf = (event: string) => EVENTS[event as keyof typeof EVENTS]?.[0] ?? event;

export function HooksPage() {
  const [value, put] = useSetting("hooks");
  const hooks: Table[] = value ?? [];
  const [open, setOpen] = useState<number | null>(null);
  const save = (next: Table[]) => put(next.length > 0 ? next : null);
  if (open !== null) {
    return (
      <HookForm
        hook={hooks[open]}
        onClose={() => setOpen(null)}
        onSave={(hook) => save(open < hooks.length ? hooks.map((one, index) => (index === open ? hook : one)) : [...hooks, hook])}
      />
    );
  }
  return (
    <Section title="Your hooks" hint="Commands of yours that run at certain moments, in every project. They get the details as JSON on their input.">
      <ul className="cards">
        {hooks.map((hook, index) => (
          <li key={index} className="card">
            <div className="card-text">
              <strong>{nameOf(hook.event)}</strong>
              {hook.tools?.length > 0 && <span className="tag">{hook.tools.join(", ")}</span>}
              <code>{hook.command}</code>
            </div>
            <IconButton label="Change this hook" onClick={() => setOpen(index)}>
              <Pencil size={15} />
            </IconButton>
            <Confirm className="icon" question="Remove this hook?" yes="Remove" onConfirm={() => void save(hooks.filter((_, other) => other !== index))}>
              <Trash2 size={15} aria-label="Remove this hook" />
            </Confirm>
          </li>
        ))}
      </ul>
      {hooks.length === 0 && <p className="nothing">There are none yet.</p>}
      <button type="button" onClick={() => setOpen(hooks.length)}>
        <Plus size={15} /> Add a hook
      </button>
    </Section>
  );
}

function HookForm({ hook, onSave, onClose }: { hook?: Table; onSave: (hook: Table) => Promise<boolean>; onClose: () => void }) {
  const [event, setEvent] = useState<string>(hook?.event ?? "turn_end");
  const [tools, setTools] = useState<string>(hook?.tools?.join(", ") ?? "");
  const [command, setCommand] = useState<string>(hook?.command ?? "");
  const [timeout, setTimeout] = useState(String(hook?.timeout_seconds ?? ""));
  const [found, setFound] = useState<Found>(null);
  const aboutTools = ["before_tool", "after_tool", "needs_approval"].includes(event);
  const save = async () => {
    if (!command.trim()) return setFound({ text: "Write the command first.", bad: true });
    if (timeout.trim() && !/^[1-9]\d*$/.test(timeout.trim())) return setFound({ text: "The time limit has to be a whole number.", bad: true });
    const names = tools.split(",").map((name) => name.trim()).filter(Boolean);
    const next: Table = { event, command: command.trim() };
    if (aboutTools && names.length > 0) next.tools = names;
    if (timeout.trim()) next.timeout_seconds = Number(timeout);
    if (await onSave(next)) onClose();
  };
  return (
    <Section title={hook ? "Change a hook" : "New hook"}>
      <Row label="When" hint={EVENTS[event as keyof typeof EVENTS]?.[1]}>
        {(id) => <Select id={id} value={event} onChange={setEvent} options={Object.entries(EVENTS).map(([value, [name]]) => [value, name])} />}
      </Row>
      {aboutTools && (
        <Row label="Only for these tools" hint="With commas between them. A * stands for anything.">
          {(id) => <input id={id} value={tools} placeholder="All tools" spellCheck={false} onChange={(e) => setTools(e.target.value)} />}
        </Row>
      )}
      <Row label="Command" wide>
        {(id) => <textarea id={id} className="lines" rows={2} spellCheck={false} value={command} onChange={(e) => setCommand(e.target.value)} />}
      </Row>
      <Row label="Time limit" hint="In seconds.">
        {(id) => <input id={id} className="number" value={timeout} placeholder="60" onChange={(e) => setTimeout(e.target.value)} />}
      </Row>
      <Result found={found} />
      <div className="form-buttons">
        <button type="button" className="primary" onClick={() => void save()}>
          Save
        </button>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
      </div>
    </Section>
  );
}
