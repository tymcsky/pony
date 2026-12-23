import { Check, CircleDot, CircleX, ExternalLink, GitMerge, GitPullRequest } from "lucide-react";
import type { PullRequest, PullStatus, SessionInfo } from "../api";
import { followPull, slashCommands } from "../store";
import { Shoe } from "./Chat";
import { openUrl } from "./Markdown";

export function describePull({ state, base, checks }: PullRequest): string {
  const failed = checks.filter((check) => check.state === "failed").length;
  const waiting = checks.filter((check) => check.state === "waiting").length;
  switch (state) {
    case "merged":
      return `Merged into ${base}`;
    case "closed":
      return "Closed";
    case "draft":
      return "Draft";
    case "conflicts":
      return `Conflicts with ${base}`;
    case "failing":
      return failed === 1 ? "1 check failed" : `${failed} checks failed`;
    case "checking":
      return `${checks.length - waiting} of ${checks.length} checks done`;
    case "changes_requested":
      return "A review asks for changes";
    case "behind":
      return `Needs the latest ${base}`;
    case "blocked":
      return "Waits for a review or another rule of the repository";
    case "ready":
      return "Ready to merge";
    case "unknown":
      return "GitHub still looks whether it can be merged";
  }
}

/** The pull request of the session's branch, and what Pony does about it. */
export function Pull({ session, busy, hasChanges }: { session: SessionInfo; busy: boolean; hasChanges: boolean }) {
  const { github: status, session_id: id } = session;
  if (!status) return null;
  const { pull, problem, on_main: onMain } = status;
  const ended = pull?.state === "merged" || pull?.state === "closed";
  const canOpen = !problem && (!pull || ended) && (hasChanges || (!onMain && !pull));
  if (!pull && !problem && !canOpen) return null;
  return (
    <section className="pull" aria-label="Pull request">
      <h2>Pull request</h2>
      {pull && <Details pull={pull} />}
      {pull && !ended && <Choices id={id} pull={pull} status={status} />}
      {canOpen && (
        <button
          type="button"
          className="rail-action"
          title="Pony commits, pushes and writes the text"
          disabled={busy}
          onClick={() => slashCommands(id).find(({ name }) => name === "pr")?.run("open")}
        >
          <GitPullRequest size={14} /> Open a pull request
        </button>
      )}
      {status.fixing && (
        <p className="pull-note">
          <Shoe size={13} /> Pony works on it
        </p>
      )}
      {status.note && <p className="pull-note">{status.note}</p>}
      {problem && <p className="warn">{problem}</p>}
    </section>
  );
}

function Details({ pull }: { pull: PullRequest }) {
  const { checks } = pull;
  const words = describePull(pull);
  return (
    <>
      <button type="button" className="link pull-title" title={pull.title} onClick={() => openUrl(pull.url)}>
        <span>
          #{pull.number} {pull.title}
        </span>
        <ExternalLink size={12} />
      </button>
      {checks.length === 0 ? (
        <p className={`pull-state ${pull.state}`}>{words}</p>
      ) : (
        <details className="checks">
          <summary className={`pull-state ${pull.state}`}>{words}</summary>
          <ul>
            {checks.map(({ name, state, url }, index) => (
              <li key={`${name}${index}`} className={state}>
                {state === "passed" ? <Check size={13} /> : state === "failed" ? <CircleX size={13} /> : <CircleDot size={13} />}
                <span className="sr-only">{state}: </span>
                {url ? (
                  <button type="button" className="link" title={name} onClick={() => openUrl(url)}>
                    {name}
                  </button>
                ) : (
                  <span title={name}>{name}</span>
                )}
              </li>
            ))}
          </ul>
        </details>
      )}
    </>
  );
}

function Choices({ id, pull, status: { fix, merge } }: { id: string; pull: PullRequest; status: PullStatus }) {
  return (
    <div className="pull-choices">
      <label title="Failed checks, review comments of people with access, and conflicts. Pony pushes each fix">
        <input type="checkbox" checked={fix} onChange={() => void followPull(id, { fix: !fix })} /> Fix problems and push
      </label>
      {pull.state === "ready" && !merge ? (
        <button type="button" className="rail-action" onClick={() => void followPull(id, { merge: true })}>
          <GitMerge size={14} /> Merge into {pull.base}
        </button>
      ) : (
        <label title="Pony merges as soon as all checks have passed and nothing else is missing">
          <input type="checkbox" checked={merge} onChange={() => void followPull(id, { merge: !merge })} /> Merge when ready
        </label>
      )}
    </div>
  );
}
