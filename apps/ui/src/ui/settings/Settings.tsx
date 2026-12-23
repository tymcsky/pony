import { Bot, Boxes, CalendarClock, FileCog, Plug, ShieldCheck, SlidersHorizontal, Smartphone, Webhook, X } from "lucide-react";
import { type ComponentType, useEffect } from "react";
import { loadSettings, useSetting, useSettings } from "../../settingsStore";
import { closeSettings, type Detail, type Grouping, openSettings, type SettingsPage, type Theme, useStore } from "../../store";
import { isPhone, VERSION } from "../../platform";
import { EditorSelect } from "../Editor";
import { MODES } from "../Composer";
import { IconButton } from "../parts";
import { AgentsPage } from "./Agents";
import { NumberSetting, Row, Section, Select, SwitchSetting, TextSetting, Toggle } from "./fields";
import { FilePage } from "./File";
import { HooksPage } from "./Hooks";
import { McpPage } from "./Mcp";
import { ModelsPage } from "./Models";
import { PhonesPage } from "./Phones";
import { SafetyPage } from "./Safety";
import { SchedulePage } from "./Schedule";

const PAGES: [SettingsPage, string, typeof Bot, ComponentType][] = [
  ["general", "General", SlidersHorizontal, GeneralPage],
  ["models", "Models", Boxes, ModelsPage],
  ["agents", "Agents", Bot, AgentsPage],
  ["mcp", "MCP servers", Plug, McpPage],
  ["safety", "Permissions", ShieldCheck, SafetyPage],
  ["hooks", "Hooks", Webhook, HooksPage],
  ["schedule", "Scheduled tasks", CalendarClock, SchedulePage],
  ["phone", "Phone", Smartphone, PhonesPage],
  ["file", "Settings file", FileCog, FilePage],
];

export function Settings({ page }: { page: SettingsPage }) {
  const info = useSettings((state) => state.info);
  const connected = useStore((state) => state.connection === "ready");
  useEffect(() => {
    if (connected) void loadSettings();
  }, [connected]);
  const [, title, , Page] = PAGES.find(([id]) => id === page)!;
  return (
    <div className="settings">
      <nav aria-label="Settings">
        <h2>Settings</h2>
        {PAGES.map(([id, name, Icon]) => (
          <button type="button" key={id} aria-current={id === page ? "page" : undefined} onClick={() => openSettings(id)}>
            <Icon size={16} /> {name}
          </button>
        ))}
      </nav>
      <div className="settings-page">
        <header>
          <h2>{title}</h2>
          <IconButton label="Close the settings" keys="Esc" onClick={closeSettings}>
            <X size={18} />
          </IconButton>
        </header>
        {info?.problem && page !== "file" && (
          <div className="settings-problem" role="alert">
            <p>The settings file has a mistake, so Pony cannot use it: {info.problem}</p>
            <button type="button" onClick={() => openSettings("file")}>
              Open the file
            </button>
          </div>
        )}
        {info && <Page key={page} />}
      </div>
    </div>
  );
}

/** Which build this is. */
function About() {
  return (
    <Section title="About">
      <Row label="Version">{(id) => <output id={id}>{VERSION}</output>}</Row>
    </Section>
  );
}

function GeneralPage() {
  const { theme, detail, grouping, notify, mode } = useStore();
  const [service, putService] = useSetting("search", "service");
  const search = service ?? "tavily";
  const put = useStore.setState;
  return (
    <>
      <Section title="This app">
        <Row label="Theme">
          {(id) => (
            <Select id={id} value={theme} onChange={(theme) => put({ theme: theme as Theme })} options={[["system", "Like the system"], ["light", "Light"], ["dark", "Dark"]]} />
          )}
        </Row>
        <Row label="Show in the chat" hint="Ctrl+O changes this too.">
          {(id) => (
            <Select
              id={id}
              value={detail}
              onChange={(detail) => put({ detail: detail as Detail })}
              options={[["normal", "Tool calls in one line"], ["thinking", "Also the thinking"], ["verbose", "Every call with its output"]]}
            />
          )}
        </Row>
        <Row label="Group sessions by">
          {(id) => (
            <Select id={id} value={grouping} onChange={(grouping) => put({ grouping: grouping as Grouping })} options={[["project", "Project"], ["state", "State"], ["none", "Nothing"]]} />
          )}
        </Row>
        <Row label="Notifications" hint="When a session is done or needs your answer while you look at something else.">
          {(id) => <Toggle id={id} value={notify} onChange={(notify) => put({ notify })} />}
        </Row>
        {!isPhone && (
          <Row label="Editor" hint="Ctrl+click on a file or a line opens it there.">
            {(id) => <EditorSelect id={id} />}
          </Row>
        )}
      </Section>
      <Section title="Sessions">
        <Row label="Permission mode of new sessions" hint={MODES[mode][1]}>
          {(id) => <Select id={id} value={mode} onChange={(mode) => put({ mode: mode as keyof typeof MODES })} options={Object.entries(MODES).map(([value, [name]]) => [value, name])} />}
        </Row>
        <SwitchSetting path={["memory"]} normal label="Memory" hint="Pony can keep notes about a project for later sessions." />
        <SwitchSetting path={["suggestions"]} normal label="Suggestions" hint="When Pony is done, it suggests your next message and other work that it came across. That is one more short request to the model. A local model only gets it while nothing else needs it." />
        <SwitchSetting path={["checkpoints"]} normal label="Checkpoints" hint="Files are saved before each turn, so that /undo can bring them back." />
        <TextSetting path={["shell"]} label="Shell" hint="The program that runs commands." placeholder="Found by Pony" />
      </Section>
      <Section title="Web search">
        <Row label="Service">
          {(id) => (
            <Select
              id={id}
              value={search}
              onChange={(next) => void putService(next)}
              options={[["tavily", "Tavily"], ["brave", "Brave"], ["searxng", "SearXNG, your own server"], ["off", "Off"]]}
            />
          )}
        </Row>
        {search === "searxng" && <TextSetting path={["search", "url"]} label="Address of your server" placeholder="http://127.0.0.1:8888" />}
        {search !== "off" && (
          <TextSetting path={["search", "key_env"]} label="Variable with the key" hint="The name of an environment variable, not the key itself." placeholder={search === "brave" ? "Brave needs one" : "None"} />
        )}
      </Section>
      <Section title="Spending" hint="At a limit, Pony pauses and asks whether it may go on. Models without a known price do not count, such as local ones.">
        <NumberSetting path={["max_cost_usd"]} label="Most that a session may cost" hint="In dollars." placeholder="No limit" />
        <NumberSetting path={["max_cost_per_day_usd"]} label="Most that a day may cost" hint="In dollars, for all sessions together." placeholder="No limit" />
      </Section>
      <About />
    </>
  );
}
