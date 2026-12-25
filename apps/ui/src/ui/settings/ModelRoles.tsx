// The one place that says which model does what. A single session, project or task can choose another one.
import type { LocalStatus } from "../../api";
import type { Table } from "../../settings";
import { useSetting, useValues } from "../../settingsStore";
import { WorksAlone } from "./WorksAlone";
import { effortOptions, ModelSelect, Row, Section, Select } from "./fields";

export function ModelRoles({ local }: { local: LocalStatus | null }) {
  const values = useValues();
  const [model, putModel] = useSetting("model");
  const [effort, putEffort] = useSetting("effort");
  const [agentModel, putAgentModel] = useSetting("agents", "model");
  const [agentEffort, putAgentEffort] = useSetting("agents", "effort");
  const [checker, putChecker] = useSetting("auto", "model");
  const [advisor, putAdvisor] = useSetting("advisor");
  return (
    <Section title="Which model does what" hint="For new sessions. A project can have its own model, and the menu below the message box changes it for one session.">
      <Row label="Main agent" hint="It talks to you.">
        {(id) => (
          <>
            <ModelSelect id={id} value={model ?? ""} normal="Default" onChange={putModel} />
            <Select label="Effort of the main agent" value={effort ?? ""} options={effortOptions("Default effort")} onChange={(next) => void putEffort(next)} />
          </>
        )}
      </Row>
      {values.agents?.enabled !== false && (
        <Row label="Sub-agents" hint="They do parts of the work.">
          {(id) => (
            <>
              <ModelSelect id={id} value={agentModel ?? ""} normal="Same as the main agent" onChange={putAgentModel} />
              <Select label="Effort of sub-agents" value={agentEffort ?? ""} options={effortOptions("Same effort")} onChange={(next) => void putAgentEffort(next)} />
            </>
          )}
        </Row>
      )}
      {values.agents?.enabled !== false && <WorksAlone values={values} local={local} />}
      <SameAddress model={model} agentModel={agentModel} models={values.models ?? {}} />
      <Row label="Checks in auto mode" hint="Decides which calls may run without asking you. A small, fast one is enough.">
        {(id) => <ModelSelect id={id} value={checker ?? ""} normal="Same as the session" onChange={putChecker} />}
      </Row>
      {values.finish_check !== false && (
        <Row label="Check of the result" hint="Looks for mistakes and for what is missing before Pony ends its work. A stronger model, for example one in the cloud, finds more. It then gets your messages and the changes in your files.">
          {(id) => <ModelSelect id={id} value={advisor ?? ""} normal="Same as the session" onChange={putAdvisor} />}
        </Row>
      )}
    </Section>
  );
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
