import type { LocalStatus } from "../../api";
import type { Table } from "../../settings";
import { worksAlone } from "../../subagents";

/** Says why there are no sub-agents although the switch for all models is on. */
export function WorksAlone({ values, local }: { values: Table; local: LocalStatus | null }) {
  const name = worksAlone(values, local?.models);
  if (!name) return null;
  const isChosen = values.agents?.model === name;
  return (
    <p className="setting-note">
      {name} works without sub-agents, so Pony starts none. To use them, choose {isChosen ? "another model for them" : "a model for them that is on another server"}, or turn them on in the settings of {name}.
    </p>
  );
}
