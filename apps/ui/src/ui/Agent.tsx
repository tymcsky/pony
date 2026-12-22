import { ArrowLeft, ArrowUp, Square } from "lucide-react";
import { useEffect } from "react";
import type { AgentInfo, SessionInfo } from "../api";
import { emptyDraft, openAgent, send, sendTo, setDraft, useStore } from "../store";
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
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      event.preventDefault();
      event.stopPropagation();
      back();
    };
    // Before the app, where Esc stops the whole session.
    window.addEventListener("keydown", key, true);
    return () => window.removeEventListener("keydown", key, true);
  }, []);
  const submit = async () => {
    if (!text.trim()) return;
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
                onClick={() => void send(session.session_id, { type: "stop_agent", name })}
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
