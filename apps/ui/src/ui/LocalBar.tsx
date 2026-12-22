import { useLocal } from "../settingsStore";
import { StartStop } from "./settings/Models";

/** Offers to start the model of the session, if it is one of this computer and does not run. */
export function LocalBar({ model }: { model: string }) {
  const local = useLocal(15_000);
  const status = local?.models.find(({ name }) => name === model);
  if (!status || status.state === "running") return null;
  if (status.state === "starting") {
    return (
      <div className="local-bar" role="status">
        <span className="dot working" />
        <span>{model} is loading.</span>
      </div>
    );
  }
  return (
    <div className="local-bar" role="status">
      <span>
        {model} does not run right now.{status.problem ? ` ${status.problem}` : ""}
      </span>
      <StartStop status={status} all={local!.models} />
    </div>
  );
}
