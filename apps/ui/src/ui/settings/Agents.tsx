import { Pencil, Plus, Trash2 } from "lucide-react";
import { useEffect, useState } from "react";
import type { AgentFile, LocalStatus, ServerInfo } from "../../api";
import { modelForm, type Table } from "../../settings";
import { loadAgents, useLocal, useSetting, useSettings, useValues } from "../../settingsStore";
import { attempt, call, markSettingsChanged, openSettings, useFolder } from "../../store";
import { IconButton } from "../parts";
import { Confirm, effortOptions, type Found, ModelSelect, NumberSetting, Result, Row, Section, Select, SwitchSetting } from "./fields";

export function AgentsPage() {
  const values = useValues();
  const local = useLocal(10_000);
  const cwd = useFolder();
  const [open, setOpen] = useState<AgentFile | "new" | null>(null);
  const [model, putModel] = useSetting("model");
  const [effort, putEffort] = useSetting("effort");
  const [agentModel, putAgentModel] = useSetting("agents", "model");
  const [agentEffort, putAgentEffort] = useSetting("agents", "effort");
  const files = useSettings((state) => state.agents);
  useEffect(() => void loadAgents(cwd), [cwd]);
  if (open) return <AgentForm agent={open === "new" ? undefined : open} onClose={() => setOpen(null)} />;
  const enabled = values.agents?.enabled !== false;
  return (
    <>
      <Section title="Main agent" hint="It talks to you, and hands parts of the work to sub-agents.">
        <Row label="Model" hint="For new sessions. The menu below the prompt box changes it for one session.">
          {(id) => <ModelSelect id={id} value={model ?? ""} normal="Default" onChange={putModel} />}
        </Row>
        <Row label="Effort" hint="How hard it thinks, if the model can choose.">
          {(id) => <Select id={id} value={effort ?? ""} options={effortOptions("Default")} onChange={(next) => void putEffort(next)} />}
        </Row>
      </Section>
      <Section title="Sub-agents">
        <SwitchSetting path={["agents", "enabled"]} normal label="Let Pony start sub-agents" />
        {enabled && (
          <>
            <Row label="Model">{(id) => <ModelSelect id={id} value={agentModel ?? ""} normal="Same as the main agent" onChange={putAgentModel} />}</Row>
            <SameAddress model={model} agentModel={agentModel} models={values.models ?? {}} />
            <Row label="Effort">
              {(id) => <Select id={id} value={agentEffort ?? ""} options={effortOptions("Same as the main agent")} onChange={(next) => void putAgentEffort(next)} />}
            </Row>
            <NumberSetting path={["agents", "max_running"]} whole label="How many work at the same time" hint="Pony can start more, and the others wait for their turn." placeholder="4" />
            <Slots name={agentModel || model || ""} values={values} local={local} />
            <SwitchSetting path={["agents", "copies"]} normal label="Work in copies of the project" hint="Several can then change files at once, and Pony merges the changes. Otherwise they take turns." />
          </>
        )}
      </Section>
      {enabled && (
        <Section title="Your own agents" hint="Pony picks one of them when its description fits the work.">
          <ul className="cards">
            {files?.agents.map((agent) => (
              <li key={agent.file} className="card">
                <div className="card-text">
                  <strong>{agent.name}</strong>
                  {agent.model && <span className="tag">{agent.model}</span>}
                  <p>{agent.description}</p>
                  {!agent.editable && <code>{agent.file}</code>}
                </div>
                {agent.editable && (
                  <>
                    <IconButton label={`Change ${agent.name}`} onClick={() => setOpen(agent)}>
                      <Pencil size={15} />
                    </IconButton>
                    <Confirm className="icon" question={`Delete ${agent.name}?`} yes="Delete" onConfirm={() => void remove(agent.file)}>
                      <Trash2 size={15} aria-label={`Delete ${agent.name}`} />
                    </Confirm>
                  </>
                )}
              </li>
            ))}
          </ul>
          {files?.agents.length === 0 && <p className="nothing">There are none yet.</p>}
          {files?.warnings.map((warning) => (
            <p key={warning} className="result bad">
              {warning}
            </p>
          ))}
          <button type="button" onClick={() => setOpen("new")}>
            <Plus size={15} /> Add an agent
          </button>
        </Section>
      )}
    </>
  );
}

async function remove(file: string) {
  const agents = await attempt(() => call("settings/delete_agent", { file }));
  if (agents) useSettings.setState({ agents });
}

/** Two models that need the same address would stop each other all the time. */
function SameAddress({ model, agentModel, models }: { model?: string; agentModel?: string; models: Record<string, Table> }) {
  const [main, sub] = [models[model ?? ""], models[agentModel ?? ""]];
  if (!main?.server || !sub?.server || model === agentModel || main.base_url !== sub.base_url) return null;
  return (
    <p className="setting-note warn">
      {model} and {agentModel} are both set to {main.base_url}, where only one of them can run. Give one of them another port if your graphics card has room for both, or use the same model for both.
    </p>
  );
}

/** Says how many agents the server can really serve, because more of them only wait. */
function Slots({ name, values, local }: { name: string; values: Table; local: LocalStatus | null }) {
  const own: Table | undefined = values.models?.[name];
  const running = local?.models.find((model) => model.name === name && model.state === "running");
  const server: Table = own?.provider || own?.base_url ? own : values;
  const { provider, base_url, api_key_env } = server;
  const [asked, setAsked] = useState<ServerInfo | null>(null);
  useEffect(() => {
    setAsked(null);
    if (!base_url || own?.server) return;
    let gone = false;
    // Nobody has to know if it does not run right now.
    call("settings/check_server", { provider, base_url, api_key_env }).then((info) => gone || setAsked(info), () => {});
    return () => void (gone = true);
  }, [name, provider, base_url, api_key_env, !own?.server]);
  if (!base_url) return null;
  const slots = running?.slots ?? (own?.server ? Number(modelForm(name, own).slots) : undefined) ?? asked?.slots ?? server.parallel_requests;
  const wanted = values.agents?.max_running ?? 4;
  if (!slots) return null;
  const isFew = slots < wanted;
  return (
    <div className={`setting-note ${isFew ? "warn" : ""}`}>
      <p>
        {name && own ? name : "Your server"} works on {slots === 1 ? "one conversation" : `${slots} conversations`} at a time, and the main agent needs one as well.{" "}
        {isFew ? `So no more than ${slots} of them really work at once, and the rest wait.` : "That is enough for this number."} More at once is possible, but each conversation then gets a smaller part of the context.
      </p>
      {own?.server && (
        <button type="button" onClick={() => openSettings("models")}>
          Change it in the model
        </button>
      )}
    </div>
  );
}

const READING = ["read_file", "grep", "glob"];

function AgentForm({ agent, onClose }: { agent?: AgentFile; onClose: () => void }) {
  const [name, setName] = useState(agent?.name ?? "");
  const [description, setDescription] = useState(agent?.description ?? "");
  const [instructions, setInstructions] = useState(agent?.instructions ?? "");
  const [model, setModel] = useState(agent?.model ?? "");
  const [tools, setTools] = useState(agent?.tools?.join(", ") ?? "");
  const isReading = [...tools.split(", ")].sort().join() === [...READING].sort().join();
  const [kind, setKind] = useState(!agent?.tools ? "all" : isReading ? "read" : "some");
  const [found, setFound] = useState<Found>(null);
  const save = async () => {
    if (!name.trim() || !description.trim() || !instructions.trim()) return setFound({ text: "An agent needs a name, a description and instructions.", bad: true });
    const chosen = kind === "read" ? READING : tools.split(",").map((tool) => tool.trim()).filter(Boolean);
    const next = { name: name.trim(), description: description.trim(), instructions, model: model || null, tools: kind === "all" ? null : chosen };
    const agents = await attempt(() => call("settings/save_agent", { file: agent?.file, agent: next }));
    if (!agents) return;
    markSettingsChanged();
    useSettings.setState({ agents });
    onClose();
  };
  return (
    <Section title={agent ? `Change ${agent.name}` : "New agent"}>
      <Row label="Name">{(id) => <input id={id} value={name} placeholder="reviewer" spellCheck={false} onChange={(e) => setName(e.target.value)} />}</Row>
      <Row label="When to use it" hint="Pony reads this to decide." wide>
        {(id) => <input id={id} value={description} placeholder="Reviews a change before it is committed" onChange={(e) => setDescription(e.target.value)} />}
      </Row>
      <Row label="Instructions" wide>
        {(id) => <textarea id={id} rows={8} value={instructions} placeholder="Look for mistakes in the logic and for missing tests." onChange={(e) => setInstructions(e.target.value)} />}
      </Row>
      <Row label="Model">{(id) => <ModelSelect id={id} value={model} normal="Same as the other sub-agents" onChange={setModel} />}</Row>
      <Row label="Tools">
        {(id) => <Select id={id} value={kind} onChange={setKind} options={[["all", "All"], ["read", "Only reading"], ["some", "Some of them"]]} />}
      </Row>
      {kind === "some" && (
        <Row label="These tools" hint="With commas between them, such as read_file, edit_file, shell, web_fetch." wide>
          {(id) => <input id={id} className="mono" value={tools} spellCheck={false} onChange={(e) => setTools(e.target.value)} />}
        </Row>
      )}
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
