import { ArrowLeft, ArrowUp, Square } from "lucide-react";
import type { AgentInfo, SessionInfo } from "../api";
import { emptyDraft, openAgent, sendTo, setDraft, stopAgent, toast, useStore } from "../store";
import { ApprovalCard, QuestionCard } from "./Approval";
import { Chat } from "./Chat";

/** The conversation of an agent that Pony started. The user can write into it. */
export function AgentChat({ session, agent }: { session: SessionInfo; agent: AgentInfo }) {
  const { id, name } = agent;
  const view = useStore((state) => state.views[id]);
  const { text } = useStore((state) => state.drafts[id]) ?? emptyDraft;
  const approval = view?.approvals[0];
  const Card = approval?.choices?.length ? QuestionCard : ApprovalCard;
  const working = ["working", "waiting"].includes(agent.state);
  const back = () => openAgent(null);
  const submit = async () => {
    if (!text.trim()) return;
    // The agent would take it for a task.
    if (/^\/[\w-]+(\s|$)/.test(text)) return toast("Commands only work in the session itself.", true);
    setDraft(id, { text: "" });
    if (!(await sendTo(id, text.trim()))) setDraft(id, { text });
  };
  return (
    <>
      <div className="agent-bar">
        <button type="button" onClick={back} title="Esc">
          <ArrowLeft size={15} /> Back to the session
        </button>
        <span className={`dot ${agent.state}`} />
        <strong>{name}</strong>
        <span className="agent-task" title={agent.task}>
          {agent.task}
        </span>
      </div>
      {view && <Chat id={id} view={view} key={id} />}
      <div className="bottom">
        {approval && <Card key={approval.id} session={id} approval={approval} more={view.approvals.length - 1} />}
        <form
          className="composer"
          onSubmit={(event) => {
            event.preventDefault();
            void submit();
          }}
        >
          <textarea
            autoFocus
            rows={1}
            aria-label={`Message to ${name}`}
            placeholder={working ? `Tell ${name} something while it works` : `Ask ${name} to go on`}
            value={text}
            onChange={({ target }) => setDraft(id, { text: target.value })}
            onKeyDown={(event) => {
              if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
              event.preventDefault();
              void submit();
            }}
          />
          <div className="composer-row">
            <span className="agent-copy">{agent.copy ? "Works in its own copy of the project" : ""}</span>
            <span className="space" />
            {working && !text.trim() ? (
              <button
                type="button"
                className="send stop"
                title={`Stop ${name}`}
                aria-label={`Stop ${name}`}
                onClick={() => stopAgent(session.session_id, name)}
              >
                <Square size={13} fill="currentColor" />
              </button>
            ) : (
              <button type="submit" className="send" title="Send (Enter)" aria-label="Send" disabled={!text.trim()}>
                <ArrowUp size={18} />
              </button>
            )}
          </div>
        </form>
      </div>
    </>
  );
}
