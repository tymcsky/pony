import { useLocal } from "../settingsStore";
import { Section } from "./settings/fields";
import { Memory, StartStop, StateLine } from "./settings/Models";

/** Starts and stops the models of the computer. They are only set up on the computer itself. */
export function PhoneModels() {
  const local = useLocal(4000);
  if (!local) return null;
  return (
    <Section title="Models" hint="The ones that Pony can start on your computer. You add and change them there.">
      <Memory local={local} />
      {local.models.length === 0 && <p className="nothing">None yet.</p>}
      <ul className="cards">
        {local.models.map((model) => (
          <li key={model.name} className="card">
            <div className="card-text">
              <strong>{model.name}</strong>
              <StateLine state={model.state} context={model.context} slots={model.slots} />
              {model.state === "stopped" && model.problem && <p className="result bad">{model.problem}</p>}
              <div className="card-buttons">
                <StartStop status={model} all={local.models} />
              </div>
            </div>
          </li>
        ))}
      </ul>
    </Section>
  );
}
