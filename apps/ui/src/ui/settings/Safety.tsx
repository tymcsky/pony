import { useSetting } from "../../settingsStore";
import { ListSetting, ModelSelect, Row, Section, SwitchSetting } from "./fields";

export function SafetyPage() {
  const [model, putModel] = useSetting("auto", "model");
  return (
    <>
      <Section
        title="Rules"
        hint={
          <>
            One rule in each line: <code>read</code>, <code>edit</code>, <code>shell</code>, <code>unsandboxed</code>, <code>fetch</code>, <code>mcp</code> or <code>memory</code>, and in brackets what it is about, such as <code>shell(cargo test *)</code>. Never wins over Ask, and Ask wins over Allow.
          </>
        }
      >
        <ListSetting path={["permissions", "allow"]} label="Allow" hint="These calls need no approval." placeholder="shell(npm test *)" />
        <ListSetting path={["permissions", "ask"]} label="Ask" hint="These always ask." placeholder="shell(git push *)" />
        <ListSetting path={["permissions", "deny"]} label="Never" hint="These never happen." placeholder="read(secrets/**)" />
      </Section>
      <Section
        title="Auto mode"
        hint="In this mode, a model looks at each call that would ask, and you only hear of those that are not a normal part of the work. Your rules still come first."
      >
        <Row label="Model that checks the calls" hint="A small, fast one is enough.">
          {(id) => <ModelSelect id={id} value={model ?? ""} normal="Same as the session" onChange={putModel} />}
        </Row>
        <ListSetting path={["auto", "notes"]} label="What it should know" hint="In your own words, one thing in each line." placeholder="Pushing to branches of my own repositories is fine" />
      </Section>
      <Section title="Sandbox" hint="It limits what commands can do to your computer, also the ones that you allowed.">
        <SwitchSetting path={["sandbox", "enabled"]} normal label="Run commands in a sandbox" />
        <SwitchSetting path={["sandbox", "network"]} normal={false} label="Let them use the network" />
        <ListSetting path={["sandbox", "hosts"]} label="Hosts they may reach anyway" hint="On Windows, after the setup that blocks the network." placeholder="github.com" />
        <ListSetting path={["sandbox", "write"]} label="More folders they may change" hint="The project's folder is always one of them." placeholder="~/.cargo" />
        <ListSetting path={["sandbox", "read"]} label="More folders they may read" hint="Only Windows limits what they can read." placeholder="~/tools" />
      </Section>
    </>
  );
}
