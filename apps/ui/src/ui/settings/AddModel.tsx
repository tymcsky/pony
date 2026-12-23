import { ArrowLeft, ChevronRight, Cloud, FileCode, MonitorPlay, Radio } from "lucide-react";
import { type ReactNode, useEffect, useState } from "react";
import type { LocalStatus, ModelFile, SettingChange } from "../../api";
import { freeName, isLlamaServer, nameOfFile, nameOfModel, newLocalModel, readOption, SERVICES, serverAddress, type Table, USUAL_SERVERS } from "../../settings";
import { change, saveKey, useSettings, useValues } from "../../settingsStore";
import { attempt, call, describeError } from "../../store";
import { openUrl } from "../Markdown";
import { gigabytes } from "../parts";
import { type Found, Result, Row, Section, Select, Toggle } from "./fields";

type Way = "online" | "running" | "start";
const WAYS: [Way, ReactNode, string, string][] = [
  ["online", <Cloud size={20} />, "An online service", "OpenRouter, OpenAI, Anthropic or another one. You need an API key."],
  ["running", <Radio size={20} />, "A server that already runs", "Ollama, LM Studio or any other, on this computer or in your network."],
  ["start", <MonitorPlay size={20} />, "A model that Pony starts", "Pony starts and stops it for you, from a model file or with a command."],
];

/** Where a model is, before it has a name. */
interface Picked {
  id: string;
  table: Table;
  key?: { service: string; key: string };
}

/** Asks what the user has, and then only for what that needs. `onEdit` opens the form for a local model. */
export function AddModel({ local, onEdit, onClose }: { local: LocalStatus | null; onEdit: (name: string, table: Table, notes?: string[]) => void; onClose: () => void }) {
  const [way, setWay] = useState<Way | null>(null);
  const [picked, setPicked] = useState<Picked | null>(null);
  const back = () => (picked ? setPicked(null) : way ? setWay(null) : onClose());
  return (
    <div className="model-editor">
      <button type="button" className="quiet back" onClick={back}>
        <ArrowLeft size={15} /> {way ? "Back" : "All models"}
      </button>
      {!way && (
        <Section title="What do you want to use?">
          <div className="ways">
            {WAYS.map(([id, icon, title, text]) => (
              <button key={id} type="button" onClick={() => setWay(id)}>
                {icon}
                <span>
                  <strong>{title}</strong>
                  <small>{text}</small>
                </span>
                <ChevronRight size={17} />
              </button>
            ))}
          </div>
        </Section>
      )}
      {/* They stay, so that going back does not lose what was found. */}
      <div hidden={!!picked}>
        {way === "online" && <Online onPick={setPicked} />}
        {way === "running" && <Running onPick={setPicked} />}
        {way === "start" && <Start llama={local && (local.llama_server ?? "")} onAdd={onEdit} />}
      </div>
      {picked && <Finish picked={picked} onDone={onClose} />}
    </div>
  );
}

function Finish({ picked: { id, table, key }, onDone }: { picked: Picked; onDone: () => void }) {
  const values = useValues();
  const taken = Object.keys(values.models ?? {});
  const [name, setName] = useState(freeName(nameOfModel(id), taken));
  const [isMain, setIsMain] = useState(!values.model);
  const [found, setFound] = useState<Found>(null);
  const save = async () => {
    const own = name.trim();
    if (!own) return setFound({ text: "Give the model a name.", bad: true });
    if (taken.includes(own)) return setFound({ text: `There already is a model called ${own}.`, bad: true });
    if (key && !(await saveKey(key.service, key.key))) return;
    const changes: SettingChange[] = [{ path: ["models", own], value: own === id ? table : { ...table, model: id } }];
    if (isMain) changes.push({ path: ["model"], value: own });
    if (await change(changes)) onDone();
  };
  return (
    <Section title={id}>
      <Row label="Name" hint="What you call it in Pony.">
        {(field) => <input id={field} autoFocus spellCheck={false} value={name} onChange={(event) => setName(event.target.value)} onKeyDown={(event) => event.key === "Enter" && void save()} />}
      </Row>
      <Row label="Use it for new sessions">{(field) => <Toggle id={field} value={isMain} onChange={setIsMain} />}</Row>
      <div className="form-buttons">
        <button type="button" className="primary" onClick={() => void save()}>
          Add the model
        </button>
      </div>
      <Result found={found} />
    </Section>
  );
}

/** The models of a server. A long list can be searched, and a name that is missing can be written. */
function ModelList({ names, onPick }: { names: string[]; onPick: (name: string) => void }) {
  const [text, setText] = useState("");
  const wanted = text.trim().toLowerCase();
  const fitting = names.filter((name) => name.toLowerCase().includes(wanted));
  const isLong = names.length > 8;
  const own = text.trim() && !names.includes(text.trim()) ? text.trim() : null;
  return (
    <>
      {(isLong || names.length === 0) && (
        <input className="find-model" autoFocus spellCheck={false} aria-label="Model" placeholder={isLong ? "Search the models" : "The name of the model"} value={text} onChange={(event) => setText(event.target.value)} />
      )}
      <ul className="files">
        {fitting.slice(0, 100).map((name) => (
          <li key={name}>
            <button type="button" onClick={() => onPick(name)}>
              {name}
            </button>
          </li>
        ))}
        {own && fitting.length === 0 && (
          <li>
            <button type="button" onClick={() => onPick(own)}>
              Use “{own}”
            </button>
          </li>
        )}
      </ul>
    </>
  );
}

function Online({ onPick }: { onPick: (picked: Picked) => void }) {
  const keys = useSettings((state) => state.keys);
  const [service, setService] = useState("openrouter");
  const [address, setAddress] = useState("");
  const [key, setKey] = useState("");
  const [models, setModels] = useState<string[] | null>(null);
  const [found, setFound] = useState<Found>(null);
  const isOther = service === "other";
  const table: Table = isOther ? { provider: "openai", base_url: serverAddress(address) } : SERVICES[service]!.table;
  const keyName = table.base_url ? `server ${table.base_url}` : service;
  const hasKey = keys.some((info) => info.service === keyName && info.source.type !== "none");
  const reset = () => {
    setModels(null);
    setFound(null);
  };
  const connect = async () => {
    reset();
    setFound({ text: "Asking the service…" });
    try {
      const info = await call("settings/check_server", { ...table, ...(key.trim() ? { key: key.trim() } : {}) });
      setModels(info.models);
      setFound(null);
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const canAsk = (!isOther || !!address.trim()) && (!!key.trim() || hasKey || isOther);
  return (
    <Section title="An online service">
      <Row label="Service">
        {(id) => (
          <Select
            id={id}
            value={service}
            onChange={(next) => {
              setService(next);
              setKey("");
              reset();
            }}
            options={[...Object.entries(SERVICES).map(([id, { name }]) => [id, name] as const), ["other", "Another one"]]}
          />
        )}
      </Row>
      {isOther && (
        <Row label="Address" hint="Its instructions often call it the base URL. It needs the API of OpenAI.">
          {(id) => <input id={id} spellCheck={false} placeholder="https://api.example.com/v1" value={address} onChange={(event) => (setAddress(event.target.value), reset())} />}
        </Row>
      )}
      <Row label="API key" hint={hasKey ? "Pony has one already. Write another one to replace it." : "You get it on the website of the service. Pony saves it in the credential store of your system."}>
        {(id) => <input id={id} type="password" autoComplete="off" placeholder={hasKey ? "Saved" : "Key"} value={key} onChange={(event) => (setKey(event.target.value), reset())} onKeyDown={(event) => event.key === "Enter" && canAsk && void connect()} />}
      </Row>
      {!models && (
        <div className="form-buttons">
          <button type="button" className="primary" disabled={!canAsk} onClick={() => void connect()}>
            Show the models
          </button>
        </div>
      )}
      <Result found={found} />
      {models && (
        <div className="inset">
          <p className="add-hint">{models.length > 0 ? "Which model do you want?" : "The service does not say which models it has. Write the name of the one that you want."}</p>
          <ModelList names={models} onPick={(id) => onPick({ id, table, ...(key.trim() ? { key: { service: keyName, key: key.trim() } } : {}) })} />
        </div>
      )}
    </Section>
  );
}

interface Server {
  name: string;
  table: Table;
  models: string[];
}

function Running({ onPick }: { onPick: (picked: Picked) => void }) {
  const values = useValues();
  const [servers, setServers] = useState<Server[] | null>(null);
  const [address, setAddress] = useState("");
  const [key, setKey] = useState("");
  const [other, setOther] = useState<Server | null>(null);
  const [found, setFound] = useState<Found>(null);
  const look = async () => {
    setServers(null);
    // The ones that Pony starts are in the list of models already.
    const own = Object.values<Table>(values.models ?? {}).filter((table) => table.server);
    const ports = own.map((table) => String(table.base_url).match(/:(\d+)/)?.[1]);
    const asked = USUAL_SERVERS.filter(({ port }) => !ports.includes(String(port))).map(async ({ name, port }) => {
      const table = { provider: "openai", base_url: `http://127.0.0.1:${port}/v1` };
      const { models } = await call("settings/check_server", table);
      return { name, table, models };
    });
    const answers = await Promise.allSettled(asked);
    // Something else can be at the same port, and has no models.
    setServers(answers.flatMap((answer) => (answer.status === "fulfilled" && (answer.value.models.length > 0 || answer.value.name === "Ollama") ? [answer.value] : [])));
  };
  useEffect(() => void look(), []);
  const connect = async () => {
    setOther(null);
    setFound({ text: "Asking the server…" });
    try {
      const table = { provider: "openai", base_url: serverAddress(address) };
      const { models } = await call("settings/check_server", { ...table, ...(key.trim() ? { key: key.trim() } : {}) });
      setOther({ name: table.base_url, table, models });
      setFound(null);
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const change = (put: () => void) => {
    put();
    setOther(null);
    setFound(null);
  };
  return (
    <>
      <Section title="Running on this computer">
        {!servers && <p className="nothing">Looking for servers…</p>}
        {servers?.map(({ name, table, models }) => (
          <div key={name} className="inset">
            <strong>{name}</strong>
            {models.length > 0 ? <ModelList names={models} onPick={(id) => onPick({ id, table })} /> : <p className="add-hint">It runs, but has no models yet. Download one first, such as with: ollama pull qwen3</p>}
            {name === "Ollama" && <p className="add-hint">Set the context length in Ollama's settings to 32K or more. Its default is often too small for an agent.</p>}
          </div>
        ))}
        {servers?.length === 0 && <p className="nothing">Pony found nothing. Start Ollama or LM Studio's server and look again, or write its address below.</p>}
        <div className="form-buttons">
          <button type="button" disabled={!servers} onClick={() => void look()}>
            Look again
          </button>
        </div>
      </Section>
      <Section title="Somewhere else">
        <Row label="Address" hint="On another computer or port.">
          {(id) => <input id={id} spellCheck={false} placeholder="192.168.1.20:11434" value={address} onChange={(event) => change(() => setAddress(event.target.value))} onKeyDown={(event) => event.key === "Enter" && address.trim() && void connect()} />}
        </Row>
        <Row label="API key" hint="Only if the server wants one.">
          {(id) => <input id={id} type="password" autoComplete="off" placeholder="None" value={key} onChange={(event) => change(() => setKey(event.target.value))} />}
        </Row>
        {!other && (
          <div className="form-buttons">
            <button type="button" disabled={!address.trim()} onClick={() => void connect()}>
              Show the models
            </button>
          </div>
        )}
        <Result found={found} />
        {other && (
          <div className="inset">
            <ModelList names={other.models} onPick={(id) => onPick({ id, table: other.table, ...(key.trim() ? { key: { service: `server ${other.table.base_url}`, key: key.trim() } } : {}) })} />
          </div>
        )}
      </Section>
    </>
  );
}

/** `llama` is where llama-server is, empty if it is missing, and `null` while nobody knows. */
function Start({ llama, onAdd }: { llama: string | null; onAdd: (name: string, table: Table, notes?: string[]) => void }) {
  const models: Record<string, Table> = useValues().models ?? {};
  const [files, setFiles] = useState<ModelFile[]>([]);
  const [text, setText] = useState("");
  const [chosen, setChosen] = useState("");
  const [found, setFound] = useState<Found>(null);
  useEffect(() => void call("local/files", {}).then(setFiles).catch(() => {}), []);
  // The program of another model is most likely the right one for the next model too.
  const other: string | undefined = Object.values(models).find(({ server }) => server?.program && isLlamaServer(server))?.server.program;
  const program = chosen || other || llama || "";
  const known = Object.values(models).map((table) => readOption(table.server?.args ?? [], "file"));
  const free = files.filter(({ path }) => !known.includes(path));
  const addFile = (path: string) => onAdd(nameOfFile(path), newLocalModel(path, program));
  const read = async (from: { script?: string; text?: string }) => {
    setFound(null);
    try {
      const { name, table, notes } = await call("local/read_command", from);
      onAdd(nameOfFile(name).replace(/^start-/, ""), table as Table, notes);
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const pick = async (title: string, kind: string, extensions: string[], use: (path: string) => unknown) => {
    const path = await attempt(() => call("app/pick_file", { title, kind, extensions }));
    if (path) await use(path);
  };
  return (
    <>
      <Section title="From a model file" hint="For .gguf files. This uses llama-server, the server of llama.cpp, which has to be installed.">
        {!program && llama !== null && <InstallLlama onChoose={() => void pick("Choose llama-server", "Programs", ["exe"], setChosen)} />}
        {free.length > 0 && (
          <div className="inset">
            <ul className="files">
              {free.map(({ name, path, bytes }) => (
                <li key={path}>
                  <button type="button" title={path} onClick={() => addFile(path)}>
                    <span>{name}</span> <small>{gigabytes(bytes / 1024 ** 2)}</small>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
        <div className="form-buttons">
          <button type="button" onClick={() => void pick("Choose a model", "Models", ["gguf"], addFile)}>
            {free.length > 0 ? "Choose another file" : "Choose a file"}
          </button>
        </div>
      </Section>
      <Section title="With a command" hint="For Ollama, LM Studio, vLLM, Docker and any other server.">
        <Row label="Command" hint="The one that you start the server with, such as ollama run qwen3 or vllm serve …" wide>
          {(id) => <textarea id={id} className="lines" rows={3} spellCheck={false} placeholder="ollama run qwen3" value={text} onChange={(event) => setText(event.target.value)} />}
        </Row>
        <div className="form-buttons">
          <button type="button" className="primary" disabled={!text.trim()} onClick={() => void read({ text })}>
            Next
          </button>
          <button type="button" onClick={() => void pick("Choose the script that starts the model", "Scripts", ["cmd", "bat", "ps1", "sh"], (script) => read({ script }))}>
            <FileCode size={15} /> Use a script instead
          </button>
        </div>
        <Result found={found} />
      </Section>
    </>
  );
}

function InstallLlama({ onChoose }: { onChoose: () => void }) {
  return (
    <div className="setting-note warn install">
      <strong>llama-server is not installed, or Pony cannot find it.</strong>
      <ol>
        <li>
          Install it in a terminal. On Windows: <code>winget install llama.cpp</code>. On macOS or Linux: <code>brew install llama.cpp</code>.
        </li>
        <li>Or download the version for your graphics card, unpack it, and choose the program here.</li>
      </ol>
      <span>Pony notices when it is installed.</span>
      <div className="form-buttons">
        <button type="button" onClick={() => openUrl("https://github.com/ggml-org/llama.cpp/releases")}>
          Open the downloads
        </button>
        <button type="button" onClick={onChoose}>
          Choose the program
        </button>
      </div>
    </div>
  );
}
