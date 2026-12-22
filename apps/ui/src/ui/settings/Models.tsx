import { FileCode, FileText, Pencil, Play, Plus, Square, Star, TerminalSquare } from "lucide-react";
import { useEffect, useState } from "react";
import type { KeyInfo, LocalModel, LocalStatus, ModelFile, ServerInfo } from "../../api";
import { freeName, modelForm, nameOfFile, newLocalModel, readOption, type Table } from "../../settings";
import { change, inTheWay, saveKey, startModel, stopModel, useLocal, useSetting, useSettings, useValues } from "../../settingsStore";
import { attempt, call, describeError, useStore } from "../../store";
import { IconButton, Menu, shortNumber } from "../parts";
import { Confirm, type Found, NumberSetting, Result, Row, Section, Select, TextField } from "./fields";
import { ModelEditor } from "./ModelEditor";

export const gigabytes = (mb: number) => `${(mb / 1024).toFixed(1)} GB`;

/** What a check found, in words. */
export function describeServer({ models, context, slots }: ServerInfo): string {
  const has = models.length === 0 ? "" : ` It has ${models.slice(0, 6).join(", ")}${models.length > 6 ? ` and ${models.length - 6} more` : ""}.`;
  const room = context ? ` Each conversation has ${shortNumber(context)} tokens.` : "";
  return `The server answers.${has}${room}${slots ? ` It works on ${slots} at a time.` : ""}`;
}

export function ModelsPage() {
  const values = useValues();
  const models: Record<string, Table> = values.models ?? {};
  const local = useLocal(4000);
  const [open, setOpen] = useState<{ name: string; table: Table; isNew: boolean } | null>(null);
  if (open) return <ModelEditor {...open} onClose={() => setOpen(null)} />;
  const add = (name: string, table: Table) => setOpen({ name: freeName(name, Object.keys(models)), table, isNew: true });
  const edit = (name: string) => setOpen({ name, table: models[name]!, isNew: false });
  const here = Object.keys(models).filter((name) => models[name]!.server);
  const others = Object.keys(models).filter((name) => !models[name]!.server);
  return (
    <>
      <Section title="On this computer" hint="Pony starts and stops the servers of these models. Models with the same address take turns, so starting one stops the other.">
        <Memory local={local} />
        <ul className="cards">
          {here.map((name) => (
            <LocalCard key={name} name={name} table={models[name]!} status={local?.models.find((model) => model.name === name)} all={local?.models ?? []} onEdit={() => edit(name)} />
          ))}
        </ul>
        <AddLocal onAdd={add} models={models} />
      </Section>
      <MainServer />
      <Section title="Other models" hint="Models with a server or with settings of their own, for a session or for sub-agents.">
        <ul className="cards">
          {others.map((name) => (
            <li key={name} className="card">
              <div className="card-text">
                <strong>{name}</strong>
                <Roles name={name} />
                <p>{whereIs(models[name]!)}</p>
              </div>
              <MakeMain name={name} />
              <IconButton label={`Change ${name}`} onClick={() => edit(name)}>
                <Pencil size={15} />
              </IconButton>
            </li>
          ))}
        </ul>
        <button type="button" onClick={() => add("", {})}>
          <Plus size={15} /> Add a model
        </button>
      </Section>
      <Keys />
    </>
  );
}

function whereIs(table: Table): string {
  const { place, url } = modelForm("", table);
  const model = table.model ? `${table.model} ` : "";
  if (place === "server") return `${model}at ${url}`;
  return `${model}${place === "main" ? "on the main server" : place === "openai" ? "at OpenAI" : "at Anthropic"}`;
}

function Roles({ name }: { name: string }) {
  const { model, agents } = useValues();
  return (
    <>
      {model === name && <span className="tag">Main agent</span>}
      {agents?.model === name && <span className="tag">Sub-agents</span>}
    </>
  );
}

function MakeMain({ name }: { name: string }) {
  const { model, agents } = useValues();
  return (
    <Menu
      end
      label={`Use ${name} for`}
      className="icon"
      button={<Star size={15} fill={model === name ? "currentColor" : "none"} />}
      items={[
        { heading: `Use ${name} for` },
        { label: "The main agent", checked: model === name, onPick: () => void change([{ path: ["model"], value: model === name ? null : name }]) },
        { label: "Sub-agents", checked: agents?.model === name, onPick: () => void change([{ path: ["agents", "model"], value: agents?.model === name ? null : name }]) },
      ]}
    />
  );
}

function Memory({ local }: { local: LocalStatus | null }) {
  const gpu = local?.gpu;
  if (!gpu) return null;
  const share = Math.min(gpu.used_mb / gpu.total_mb, 1);
  return (
    <div className="memory">
      <span>{gpu.name}</span>
      <div className="bar" role="meter" aria-label="Graphics memory in use" aria-valuemin={0} aria-valuemax={gpu.total_mb} aria-valuenow={gpu.used_mb}>
        <span className={share > 0.92 ? "full" : ""} style={{ width: `${share * 100}%` }} />
      </div>
      <span>
        {gigabytes(gpu.used_mb)} of {gigabytes(gpu.total_mb)} in use
      </span>
    </div>
  );
}

const STATES = { running: "Running", starting: "Loading the model…", stopped: "Not running" };

function LocalCard({ name, table, status, all, onEdit }: { name: string; table: Table; status?: LocalModel; all: LocalModel[]; onEdit: () => void }) {
  const [log, setLog] = useState<string | null>(null);
  const state = status?.state ?? "stopped";
  const form = modelForm(name, table);
  const context = status?.context ?? (Number(form.context) || undefined);
  const slots = status?.slots ?? (Number(form.slots) || undefined);
  const file = form.file.split(/[\\/]/).at(-1);
  useEffect(() => {
    if (log === null) return;
    const timer = setInterval(() => void readLog(), 2000);
    return () => clearInterval(timer);
  }, [log === null]);
  const readLog = async () => setLog(await call("local/log", { name }).catch(describeError));
  return (
    <li className="card">
      <div className="card-text">
        <strong>{name}</strong>
        <Roles name={name} />
        <p className="local-state">
          <span className={`dot ${state === "running" ? "on" : state === "starting" ? "working" : ""}`} /> {STATES[state]}
          {context && ` · ${shortNumber(context)} tokens per conversation`}
          {slots && slots > 1 && ` · ${slots} at a time`}
        </p>
        <code title={form.file}>{file || form.program}</code>
        {state === "stopped" && status?.problem && <p className="result bad">{status.problem}</p>}
        <div className="card-buttons">
          {status && <StartStop status={status} all={all} />}
          <button type="button" className="quiet" aria-expanded={log !== null} onClick={() => (log === null ? void readLog() : setLog(null))}>
            <FileText size={14} /> {log === null ? "Log" : "Hide the log"}
          </button>
        </div>
        {log !== null && <pre className="log">{log || "There is no log yet. A server that Pony did not start keeps its own."}</pre>}
      </div>
      <MakeMain name={name} />
      <IconButton label={`Change ${name}`} onClick={onEdit}>
        <Pencil size={15} />
      </IconButton>
    </li>
  );
}

/** Starts or stops a model, and asks first if a session needs the server right now. */
export function StartStop({ status, all }: { status: LocalModel; all: LocalModel[] }) {
  const busy = useStore((state) => Object.values(state.sessions).some((session) => session.state !== "idle"));
  if (status.state !== "stopped") {
    return (
      <Confirm question={busy ? "A session is at work. Stop the model anyway?" : null} yes="Stop it" onConfirm={() => void stopModel(status.name)}>
        <Square size={13} /> Stop
      </Confirm>
    );
  }
  const other = inTheWay(status, all);
  const question = other && busy ? `A session is at work. Stop ${other} anyway?` : null;
  return (
    <Confirm question={question} yes="Switch" className="primary" onConfirm={() => void startModel(status.name)}>
      <Play size={13} /> {other ? `Start, and stop ${other}` : "Start"}
    </Confirm>
  );
}

function AddLocal({ onAdd, models }: { onAdd: (name: string, table: Table) => void; models: Record<string, Table> }) {
  const [files, setFiles] = useState<ModelFile[] | null>(null);
  const [pasting, setPasting] = useState(false);
  const [text, setText] = useState("");
  const [found, setFound] = useState<Found>(null);
  // The program of another model is most likely the right one for the next model too.
  const program: string = Object.values(models).find((table) => table.server?.program)?.server.program ?? "";
  const known = Object.values(models).map((table) => readOption(table.server?.args ?? [], "file"));
  const addFile = (path: string) => onAdd(nameOfFile(path), newLocalModel(path, program));
  const read = async (from: { script?: string; text?: string }) => {
    setFound(null);
    try {
      const { program, args } = await call("local/read_command", from);
      const port = readOption(args, "port") ?? "8080";
      const file = from.script ?? readOption(args, "file") ?? program;
      onAdd(nameOfFile(file).replace(/^start-/, ""), { base_url: `http://127.0.0.1:${port}`, server: { program, args } });
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const pickFile = async () => {
    const path = await attempt(() => call("app/pick_file", { title: "Choose a model", kind: "Models", extensions: ["gguf"] }));
    if (path) addFile(path);
  };
  const pickScript = async () => {
    const script = await attempt(() => call("app/pick_file", { title: "Choose the script that starts the model", kind: "Scripts", extensions: ["cmd", "bat", "ps1", "sh"] }));
    if (script) await read({ script });
  };
  return (
    <>
      <div className="form-buttons">
        <button type="button" aria-expanded={files !== null} onClick={() => (files ? setFiles(null) : void attempt(() => call("local/files", {})).then((all) => setFiles(all ?? [])))}>
          <Plus size={15} /> Add a model file
        </button>
        <button type="button" onClick={() => void pickScript()}>
          <FileCode size={15} /> From a script
        </button>
        <button type="button" aria-expanded={pasting} onClick={() => setPasting(!pasting)}>
          <TerminalSquare size={15} /> From a command
        </button>
      </div>
      <Result found={found} />
      {files && (
        <div className="inset">
          <ul className="files">
            {files
              .filter(({ path }) => !known.includes(path))
              .map(({ name, path, bytes }) => (
                <li key={path}>
                  <button type="button" title={path} onClick={() => addFile(path)}>
                    <span>{name}</span> <small>{gigabytes(bytes / 1024 ** 2)}</small>
                  </button>
                </li>
              ))}
          </ul>
          <button type="button" onClick={() => void pickFile()}>
            Choose another file
          </button>
        </div>
      )}
      {pasting && (
        <div className="inset">
          <Row label="Command" hint="The one that you start the server with, or a whole script." wide>
            {(id) => <textarea id={id} autoFocus className="lines" rows={5} spellCheck={false} placeholder="llama-server -m model.gguf -c 65536 --jinja" value={text} onChange={(event) => setText(event.target.value)} />}
          </Row>
          <button type="button" className="primary" disabled={!text.trim()} onClick={() => void read({ text })}>
            Read it
          </button>
        </div>
      )}
    </>
  );
}

function MainServer() {
  const values = useValues();
  const [provider] = useSetting("provider");
  const [url] = useSetting("base_url");
  const [isOwn, setIsOwn] = useState(!!url);
  const [found, setFound] = useState<Found>(null);
  useEffect(() => setIsOwn(!!url), [url]);
  const place = isOwn ? "own" : (provider ?? "anthropic");
  const choose = (next: string) => {
    setFound(null);
    if (next === "own") return setIsOwn(true);
    setIsOwn(false);
    void change([
      { path: ["base_url"], value: null },
      { path: ["api_key_env"], value: null },
      { path: ["provider"], value: next === "openai" ? next : null },
    ]);
  };
  const check = async () => {
    setFound({ text: "Asking the server…" });
    try {
      setFound({ text: describeServer(await call("settings/check_server", { provider, base_url: url, api_key_env: values.api_key_env })) });
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  return (
    <Section title="Main server" hint="All models without a server of their own are here.">
      <Row label="Where it is">
        {(id) => <Select id={id} value={place} onChange={choose} options={[["anthropic", "Anthropic"], ["openai", "OpenAI"], ["own", "My own address"]]} />}
      </Row>
      {isOwn && (
        <>
          <Row label="Address" hint="Such as the one of llama-server, Ollama, LM Studio or OpenRouter.">
            {(id) => <TextField id={id} value={url ?? ""} placeholder="http://127.0.0.1:8080" onSave={(next) => (next ? change([{ path: ["base_url"], value: next }]) : false)} />}
          </Row>
          <Row label="API" hint="OpenAI's is the more common one. llama-server has both.">
            {(id) => <Select id={id} value={provider ?? "anthropic"} onChange={(next) => void change([{ path: ["provider"], value: next === "openai" ? next : null }])} options={[["anthropic", "Anthropic"], ["openai", "OpenAI"]]} />}
          </Row>
          <NumberSetting path={["context_tokens"]} whole label="Context limit" hint="In tokens, if the server does not say it." placeholder="From the server" />
          <NumberSetting path={["parallel_requests"]} whole label="Requests at once" hint="How many the server works on at a time, if it does not say it." placeholder="From the server" />
        </>
      )}
      <div className="form-buttons">
        <button type="button" disabled={isOwn && !url} onClick={() => void check()}>
          Check
        </button>
      </div>
      <Result found={found} />
    </Section>
  );
}

function Keys() {
  const keys = useSettings((state) => state.keys);
  return (
    <Section title="API keys" hint="Pony saves them in the credential store of your system, not in the settings file. Models on this computer need none.">
      {keys.map((info) => (
        <KeyRow key={info.service} info={info} />
      ))}
    </Section>
  );
}

const SERVICES: Record<string, string> = { anthropic: "Anthropic", openai: "OpenAI" };

function KeyRow({ info: { service, source } }: { info: KeyInfo }) {
  const [text, setText] = useState("");
  const name = SERVICES[service] ?? service.replace(/^server /, "");
  const save = async () => {
    if (await saveKey(service, text)) setText("");
  };
  return (
    <Row label={name} hint={source.type === "variable" ? `Comes from the variable ${source.name}.` : source.type === "saved" ? "Saved." : "None."}>
      {(id) => (
        <>
          <input
            id={id}
            type="password"
            autoComplete="off"
            placeholder={source.type === "saved" ? "Another key" : "Key"}
            value={text}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && text.trim() && void save()}
          />
          {text.trim() ? (
            <button type="button" className="primary" onClick={() => void save()}>
              Save
            </button>
          ) : (
            source.type === "saved" && (
              <Confirm question="Delete this key?" yes="Delete" onConfirm={() => void saveKey(service, null)}>
                Delete
              </Confirm>
            )
          )}
        </>
      )}
    </Row>
  );
}
