import { ArrowLeft, FolderOpen } from "lucide-react";
import { useState } from "react";
import type { SettingChange } from "../../api";
import { isLlamaServer, type ModelForm, modelForm, type ModelNumber, modelTable, type Place, type Table } from "../../settings";
import { change, saveKey, useSettings, useValues } from "../../settingsStore";
import { attempt, call, describeError } from "../../store";
import { IconButton, shortNumber } from "../parts";
import { Confirm, effortOptions, type Found, Result, Row, Section, Select, Toggle } from "./fields";
import { describeServer } from "./Models";

const PLACES: [Place, string][] = [
  ["local", "On this computer"],
  ["server", "At an address"],
  ["anthropic", "Anthropic"],
  ["openai", "OpenAI"],
  ["main", "On the default server"],
];

export function ModelEditor({ name: before, table, isNew, notes, onClose }: { name: string; table: Table; isNew: boolean; notes?: string[]; onClose: (saved: boolean) => void }) {
  const values = useValues();
  const running = useSettings((state) => state.local?.models.some((model) => model.name === before && model.state !== "stopped"));
  const [form, setForm] = useState<ModelForm>(() => modelForm(before, table));
  const [key, setKey] = useState("");
  const [found, setFound] = useState<Found>(null);
  const put = (next: Partial<ModelForm>) => setForm((form) => ({ ...form, ...next }));
  const { place } = form;
  const isLocal = place === "local";
  const isLlama = isLocal && isLlamaServer(form);
  const keyName = place === "server" ? `server ${form.url.trim().replace(/\/+$/, "")}` : place === "openai" || place === "anthropic" ? place : null;
  const hasKey = useSettings((state) => state.keys.some(({ service, source }) => service === keyName && source.type !== "none"));
  const total = Number(form.context) * Math.max(Number(form.slots) || 1, 1);

  const save = async () => {
    try {
      const name = form.name.trim();
      const next = modelTable(form, table);
      if ((isNew || name !== before) && values.models?.[name]) throw new Error(`There already is a model called ${name}.`);
      const changes: SettingChange[] = [{ path: ["models", name], value: next }];
      if (!isNew && name !== before) {
        changes.unshift({ path: ["models", before], value: null });
        // Whatever used the old name goes on with the new one.
        if (values.model === before) changes.push({ path: ["model"], value: name });
        if (values.agents?.model === before) changes.push({ path: ["agents", "model"], value: name });
      }
      if (!(await change(changes))) return;
      if (key.trim() && keyName && !(await saveKey(keyName, key))) return;
      onClose(true);
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const remove = async () => {
    const changes: SettingChange[] = [{ path: ["models", before], value: null }];
    if (values.model === before) changes.push({ path: ["model"], value: null });
    if (values.agents?.model === before) changes.push({ path: ["agents", "model"], value: null });
    if (await change(changes)) onClose(true);
  };
  const check = async () => {
    setFound({ text: "Asking the server…" });
    try {
      const { provider, base_url, api_key_env } = modelTable(form, table);
      setFound({ text: describeServer(await call("settings/check_server", { provider, base_url, api_key_env, ...(key.trim() ? { key: key.trim() } : {}) })) });
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  const pick = async (field: "program" | "file" | "draft" | "vision") => {
    const what = field === "program" ? { title: "Choose the server program", kind: "Programs", extensions: ["exe"] } : { title: "Choose a model", kind: "Models", extensions: ["gguf"] };
    const path = await attempt(() => call("app/pick_file", what));
    if (path) put({ [field]: path });
  };

  const text = (field: "name" | "url" | "model" | "keyVariable" | "context" | "slots" | "layers" | "port" | "more", label: string, options: { hint?: string; placeholder?: string; wide?: boolean; number?: boolean } = {}) => (
    <Row label={label} hint={options.hint} wide={options.wide}>
      {(id) => (
        <input
          id={id}
          className={options.number ? "number" : options.wide ? "mono" : ""}
          inputMode={options.number ? "numeric" : undefined}
          spellCheck={false}
          placeholder={options.placeholder}
          value={form[field]}
          onChange={(event) => put({ [field]: event.target.value })}
        />
      )}
    </Row>
  );
  const path = (field: "program" | "file" | "draft" | "vision", label: string, hint?: string, placeholder?: string) => (
    <Row label={label} hint={hint} wide>
      {(id) => (
        <span className="path-field">
          <input id={id} className="mono" spellCheck={false} placeholder={placeholder} value={form[field]} onChange={(event) => put({ [field]: event.target.value })} />
          <IconButton label={`Choose: ${label}`} onClick={() => void pick(field)}>
            <FolderOpen size={16} />
          </IconButton>
        </span>
      )}
    </Row>
  );
  const number = (field: ModelNumber, label: string, hint?: string, placeholder = "Default") => (
    <Row label={label} hint={hint}>
      {(id) => (
        <input id={id} className="number" inputMode="decimal" placeholder={placeholder} value={form.numbers[field]} onChange={(event) => put({ numbers: { ...form.numbers, [field]: event.target.value.replace(",", ".") } })} />
      )}
    </Row>
  );

  return (
    <div className="model-editor">
      <button type="button" className="quiet back" onClick={() => onClose(false)}>
        <ArrowLeft size={15} /> {isNew ? "Back" : "All models"}
      </button>
      <Section title={isNew ? "New model" : before}>
        {isLocal &&
          notes?.map((note) => (
            <p key={note} className="setting-note">
              {note}
            </p>
          ))}
        {text("name", "Name", { hint: "What you call it in Pony." })}
        {!isLlama && text("model", "What the server calls it", { placeholder: form.name || "The same name" })}
        {place === "server" && text("url", "Address", { placeholder: "https://openrouter.ai/api/v1" })}
        {keyName && (
          <Row label="API key" hint="Pony saves it in the credential store of your system.">
            {(id) => <input id={id} type="password" autoComplete="off" placeholder={hasKey ? "Saved" : "None"} value={key} onChange={(event) => setKey(event.target.value)} />}
          </Row>
        )}
        {isLlama && (
          <>
            {path("file", "Model file")}
            {path("vision", "File for pictures", "With it, a model that can see gets pictures and screenshots. It belongs to the model, and often has mmproj in its name.", "None")}
            {text("context", "Context of each conversation", { number: true, placeholder: "From the model", hint: "In tokens. More needs more graphics memory." })}
            {text("slots", "Conversations at once", { number: true, placeholder: "Automatic", hint: "Each sub-agent that works needs one, and so does the main agent." })}
            {total > 0 && Number(form.slots) > 1 && form.subAgents && (
              <p className="setting-note">
                Together they need room for {shortNumber(total)} tokens. If the graphics memory is not enough, give each one less.
              </p>
            )}
          </>
        )}
        <Row label="Work with sub-agents" hint="Turn this off for a model that should have its server to itself, with one conversation and all of the context.">
          {(id) => <Toggle id={id} value={form.subAgents} onChange={(subAgents) => put({ subAgents })} />}
        </Row>
        {isLlama && !form.subAgents && Number(form.slots) > 1 && (
          <p className="setting-note">
            Without sub-agents, one conversation at once is enough{total > 0 && <>, and it can have all {shortNumber(total)} tokens</>}.
          </p>
        )}
        {values.agents?.enabled === false && form.subAgents && <p className="setting-note">Sub-agents are off for all models now, under Agents.</p>}
      </Section>
      {/* A server that Pony does not know may need more than the command says. */}
      <details className="advanced" open={isNew && isLocal && !isLlama && !table.model}>
        <summary>Advanced</summary>
        <Section title="Where it is">
          <Row label="Where it runs">{(id) => <Select id={id} value={place} onChange={(place) => put({ place: place as Place })} options={PLACES} />}</Row>
          {place === "server" && (
            <>
              <ApiRow form={form} put={put} />
              {text("keyVariable", "Variable with the key", { hint: "The name of an environment variable. It is used instead of a saved key." })}
            </>
          )}
        </Section>
        {isLocal && (
          <Section title="Server" hint={isLlama ? "These are options of llama-server. A change needs a new start of the model." : "Pony passes the options on as they are."}>
            {path("program", "Program", undefined, "llama-server")}
            {isLlama && (
              <>
                {text("layers", "Layers on the graphics card", { number: true, placeholder: "Automatic", hint: "99 puts all of them there. Fewer save graphics memory, and are slower." })}
                <Row label="Precision of the context" hint="8 bits need half the memory of 16, with almost the same quality.">
                  {(id) => <Select id={id} value={form.cache} onChange={(cache) => put({ cache })} options={[["", "Default, 16 bits"], ["f16", "16 bits"], ["q8_0", "8 bits"], ["q4_0", "4 bits"]]} />}
                </Row>
                {path("draft", "Draft model", "A small model that guesses ahead, which makes the large one faster. It needs graphics memory too.", "None")}
                {form.vision && (
                  <Row label="Read pictures on" hint="The processor is slower, but needs no graphics memory for this.">
                    {(id) => <Select id={id} value={form.visionOnProcessor ? "processor" : ""} onChange={(on) => put({ visionOnProcessor: on === "processor" })} options={[["", "The graphics card"], ["processor", "The processor"]]} />}
                  </Row>
                )}
              </>
            )}
            {text("port", "Port", { number: true, placeholder: "8080", hint: isLlama ? "Models with the same port take turns." : "Where the server answers." })}
            {!isLlama && <ApiRow form={form} put={put} />}
            <Row label={isLlama ? "More options" : "Options"} hint="As on the command line." wide>
              {(id) => <textarea id={id} className="lines" rows={3} spellCheck={false} value={form.more} onChange={(event) => put({ more: event.target.value })} />}
            </Row>
            <Row label="Environment variables" hint="One on each line, such as NAME=value." wide>
              {(id) => <textarea id={id} className="lines" rows={2} spellCheck={false} value={form.env} onChange={(event) => put({ env: event.target.value })} />}
            </Row>
          </Section>
        )}
        <Section title="Pictures">
          <Row label="The model can see pictures" hint="Pony asks the server. Choose it here if that is wrong.">
            {(id) => <Select id={id} value={form.images} onChange={(images) => put({ images })} options={[["", "As the server says"], ["true", "Yes"], ["false", "No"]]} />}
          </Row>
        </Section>
        <Section title="Thinking">
          <Row label="Effort">{(id) => <Select id={id} value={form.effort} options={effortOptions("As in the session")} onChange={(effort) => put({ effort })} />}</Row>
          {number("max_thinking_tokens", "Thinking limit", "In tokens, for llama-server. 0 turns thinking off.", "No limit")}
        </Section>
        <Section title="Choice of words" hint="The maker of a model often recommends values. Current Claude and OpenAI models only take the defaults.">
          {number("temperature", "Temperature", "Lower is more predictable, higher is more varied.")}
          {number("top_p", "Top P")}
          {number("top_k", "Top K")}
          {number("min_p", "Min P", "Only for llama-server, like the next two.")}
          {number("repeat_penalty", "Repeat penalty", "A little above 1 helps a model that goes in circles.")}
          {number("presence_penalty", "Presence penalty")}
        </Section>
        <Section title="Limits and prices">
          {number("max_output_tokens", "Longest reply", "In tokens, with the thinking.")}
          {number("context_tokens", "Context that Pony uses", "In tokens. Less than the server has keeps small models on track.", "All of it")}
          {/* llama-server says it, and has its own field above. */}
          {(!isLlama || table.parallel_requests != null) && number("parallel_requests", "Requests at once", "If the server does not say it.", "From the server")}
          {number("input_price", "Price for input", "In dollars for a million tokens, for the cost limits.", "None")}
          {number("output_price", "Price for output", undefined, "None")}
        </Section>
      </details>
      <div className="form-buttons sticky">
        <button type="button" className="primary" onClick={() => void save()}>
          Save
        </button>
        <button type="button" onClick={() => onClose(false)}>
          Cancel
        </button>
        {!isLocal && (
          <button type="button" onClick={() => void check()}>
            Check
          </button>
        )}
        <Result found={found} />
        {!isNew && (
          <Confirm className="quiet end" disabled={running} question={`Remove ${before}?`} yes="Remove" onConfirm={() => void remove()}>
            <span title={running ? "Stop it first." : undefined}>Remove</span>
          </Confirm>
        )}
      </div>
    </div>
  );
}

function ApiRow({ form, put }: { form: ModelForm; put: (next: Partial<ModelForm>) => void }) {
  return (
    <Row label="API" hint="OpenAI's is the more common one.">
      {(id) => <Select id={id} value={form.api} onChange={(api) => put({ api: api as ModelForm["api"] })} options={[["openai", "OpenAI"], ["anthropic", "Anthropic"]]} />}
    </Row>
  );
}
