import { Pencil, Plus, Trash2 } from "lucide-react";
import { useState } from "react";
import { readMcpJson, readPairs, splitWords, joinWords, type Table, writePairs } from "../../settings";
import { change, useValues } from "../../settingsStore";
import { call, describeError } from "../../store";
import { IconButton } from "../parts";
import { Confirm, type Found, Result, Row, Section, Select, Toggle } from "./fields";

export function McpPage() {
  const servers: Record<string, Table> = useValues().mcp ?? {};
  // The name of the open one, or an empty one for a new server.
  const [open, setOpen] = useState<string | null>(null);
  const [pasting, setPasting] = useState(false);
  if (open !== null) return <McpForm key={open} name={open} server={servers[open]} taken={Object.keys(servers)} onClose={() => setOpen(null)} />;
  return (
    <Section title="Your MCP servers" hint="They give Pony more tools, in every project. Each new tool asks before it runs for the first time. New sessions, and idle ones that are open, use what you set here.">
      <ul className="cards">
        {Object.entries(servers).map(([name, server]) => (
          <McpCard key={name} name={name} server={server} onEdit={() => setOpen(name)} />
        ))}
      </ul>
      {Object.keys(servers).length === 0 && <p className="nothing">There are none yet.</p>}
      {pasting ? (
        <PasteJson onClose={() => setPasting(false)} />
      ) : (
        <div className="form-buttons">
          <button type="button" onClick={() => setOpen("")}>
            <Plus size={15} /> Add a server
          </button>
          <button type="button" onClick={() => setPasting(true)}>
            Paste JSON
          </button>
        </div>
      )}
    </Section>
  );
}

function McpCard({ name, server, onEdit }: { name: string; server: Table; onEdit: () => void }) {
  const [found, setFound] = useState<Found>(null);
  const [busy, setBusy] = useState("");
  const enabled = server.enabled !== false;
  const run = async (what: string, work: () => Promise<string>) => {
    setBusy(what);
    setFound(null);
    try {
      setFound({ text: await work() });
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
    setBusy("");
  };
  const check = async () => {
    const tools = await call("settings/check_mcp", { name });
    return tools.length > 0 ? `It works, and offers ${tools.join(", ")}.` : "It works, but offers no tools.";
  };
  const signIn = async () => {
    await call("settings/mcp_sign_in", { name });
    return `Signed in. ${await check()}`;
  };
  const signOut = async () => {
    await call("settings/mcp_sign_out", { name });
    return "Signed out.";
  };
  return (
    <li className={`card ${enabled ? "" : "off"}`}>
      <div className="card-text">
        <strong>{name}</strong>
        <code>{server.url ?? joinWords([server.command ?? "", ...(server.args ?? [])])}</code>
        <Result found={found} />
        <div className="card-buttons">
          <button type="button" disabled={!!busy} onClick={() => void run("check", check)}>
            {busy === "check" ? "Checking…" : "Check"}
          </button>
          {server.url && !server.headers?.Authorization && (
            <>
              <button type="button" disabled={!!busy} onClick={() => void run("sign", signIn)}>
                {busy === "sign" ? "Waiting for your browser…" : "Sign in"}
              </button>
              <button type="button" className="quiet" disabled={!!busy} onClick={() => void run("out", signOut)}>
                Sign out
              </button>
            </>
          )}
        </div>
      </div>
      <Toggle label={`Use ${name}`} value={enabled} onChange={(on) => void change([{ path: ["mcp", name, "enabled"], value: on ? null : false }])} />
      <IconButton label={`Change ${name}`} onClick={onEdit}>
        <Pencil size={15} />
      </IconButton>
      <Confirm className="icon" question={`Remove ${name}?`} yes="Remove" onConfirm={() => void change([{ path: ["mcp", name], value: null }])}>
        <Trash2 size={15} aria-label={`Remove ${name}`} />
      </Confirm>
    </li>
  );
}

function PasteJson({ onClose }: { onClose: () => void }) {
  const [text, setText] = useState("");
  const [found, setFound] = useState<Found>(null);
  const add = async () => {
    try {
      const servers = Object.entries(readMcpJson(text));
      if (await change(servers.map(([name, value]) => ({ path: ["mcp", name], value })))) onClose();
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  return (
    <div className="inset">
      <Row label="JSON" hint="Most servers show it in their instructions, for Claude or for Cursor. A server with the same name is replaced." wide>
        {(id) => <textarea id={id} autoFocus className="lines" rows={8} spellCheck={false} placeholder={'{ "mcpServers": { … } }'} value={text} onChange={(event) => setText(event.target.value)} />}
      </Row>
      <Result found={found} />
      <div className="form-buttons">
        <button type="button" className="primary" disabled={!text.trim()} onClick={() => void add()}>
          Add
        </button>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function McpForm({ name: before, server = {}, taken, onClose }: { name: string; server?: Table; taken: string[]; onClose: () => void }) {
  const [name, setName] = useState(before);
  const [kind, setKind] = useState(server.url ? "url" : "command");
  const [address, setAddress] = useState<string>(server.url ?? joinWords([server.command ?? "", ...(server.args ?? [])].filter(Boolean)));
  const [pairs, setPairs] = useState(server.url ? writePairs(server.headers, ":") : writePairs(server.env, "="));
  const [tools, setTools] = useState<string>(server.tools?.join(", ") ?? "");
  const [timeout, setTimeout] = useState(String(server.timeout_seconds ?? ""));
  const [client, setClient] = useState<string>(server.client_id ?? "");
  const [port, setPort] = useState(String(server.callback_port ?? ""));
  const [found, setFound] = useState<Found>(null);
  const isUrl = kind === "url";
  const save = async () => {
    try {
      const wanted = name.trim();
      if (!wanted) throw new Error("Give the server a name.");
      if (wanted !== before && taken.includes(wanted)) throw new Error(`There already is a server called ${wanted}.`);
      const whole = (text: string, what: string) => {
        if (!text.trim()) return undefined;
        if (!/^[1-9]\d*$/.test(text.trim())) throw new Error(`${what} has to be a whole number.`);
        return Number(text);
      };
      const next: Table = {};
      if (server.enabled !== undefined) next.enabled = server.enabled;
      const values = readPairs(pairs, isUrl ? ":" : "=");
      if (isUrl) {
        if (!/^https?:\/\/\S+$/.test(address.trim())) throw new Error("The address has to start with http:// or https://.");
        next.url = address.trim();
        if (client.trim()) next.client_id = client.trim();
        next.callback_port = whole(port, "The port");
      } else {
        const [command, ...args] = splitWords(address);
        if (!command) throw new Error("Write the command first.");
        next.command = command;
        if (args.length > 0) next.args = args;
      }
      if (Object.keys(values).length > 0) next[isUrl ? "headers" : "env"] = values;
      const names = tools.split(",").map((tool) => tool.trim()).filter(Boolean);
      if (names.length > 0) next.tools = names;
      next.timeout_seconds = whole(timeout, "The time limit");
      const changes = [{ path: ["mcp", wanted], value: next as unknown }];
      if (before && before !== wanted) changes.unshift({ path: ["mcp", before], value: null });
      if (await change(changes)) onClose();
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
    }
  };
  return (
    <Section title={before ? `Change ${before}` : "New MCP server"}>
      <Row label="Name">{(id) => <input id={id} value={name} spellCheck={false} onChange={(e) => setName(e.target.value)} />}</Row>
      <Row label="What it is">
        {(id) => <Select id={id} value={kind} onChange={setKind} options={[["command", "A program on this computer"], ["url", "An address"]]} />}
      </Row>
      <Row label={isUrl ? "Address" : "Command"} wide hint={isUrl ? undefined : "With its options. Put quotes around parts with spaces. It runs outside the sandbox."}>
        {(id) => <input id={id} className="mono" value={address} spellCheck={false} placeholder={isUrl ? "https://example.com/mcp" : "npx -y @example/docs-server"} onChange={(e) => setAddress(e.target.value)} />}
      </Row>
      <Row
        label={isUrl ? "Headers" : "Environment variables"}
        hint={
          <>
            One in each line, such as <code>{isUrl ? "Authorization: Bearer ${TOKEN}" : "TOKEN=${TOKEN}"}</code>. <code>{"${TOKEN}"}</code> takes a variable of your system, so that the secret is not in the file.
          </>
        }
        wide
      >
        {(id) => <textarea id={id} className="lines" rows={2} spellCheck={false} value={pairs} onChange={(e) => setPairs(e.target.value)} />}
      </Row>
      <Row label="Only these tools" hint="With commas between them. Fewer tools leave more context, which helps small models." wide>
        {(id) => <input id={id} className="mono" value={tools} spellCheck={false} placeholder="All tools" onChange={(e) => setTools(e.target.value)} />}
      </Row>
      <Row label="Time limit of a call" hint="In seconds.">
        {(id) => <input id={id} className="number" value={timeout} placeholder="300" onChange={(e) => setTimeout(e.target.value)} />}
      </Row>
      {isUrl && (
        <>
          <Row label="Client ID" hint="Only for servers that do not let Pony register itself.">
            {(id) => <input id={id} value={client} spellCheck={false} onChange={(e) => setClient(e.target.value)} />}
          </Row>
          <Row label="Callback port" hint="The one that you registered with the client ID.">
            {(id) => <input id={id} className="number" value={port} onChange={(e) => setPort(e.target.value)} />}
          </Row>
        </>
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
