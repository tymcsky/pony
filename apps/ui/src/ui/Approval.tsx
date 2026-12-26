import { Fragment, useEffect, useRef, useState } from "react";
import type { Approval, Decision } from "../api";
import { splitFiles } from "../diff";
import { splitQuestion } from "../session";
import { answer, send } from "../store";
import { Diff } from "./Diff";
import { Markdown } from "./Markdown";

/** A click only counts after this long. The question may appear just as the user clicks. */
const SETTLE = 400;

const QUESTIONS: Record<string, string> = {
  shell: "Run this command?",
  edit_file: "Make this change?",
  write_file: "Write this file?",
  rename: "Rename this everywhere?",
  move_code: "Move this code?",
  open_app: "Open this app?",
  web_fetch: "Load this page?",
  remember: "Save this note for later sessions?",
  present_plan: "Go ahead with this plan?",
};

// The card goes away with the answer. It only stays if the answer did not arrive, and then the
// buttons have to work again.

/** A question of the model with choices, rather than for a permission. */
export function QuestionCard({ session, approval, more }: { session: string; approval: Approval; more: number }) {
  const [ready, setReady] = useState(false);
  const [text, setText] = useState("");
  const { question, explanations } = splitQuestion(approval);
  useEffect(() => {
    const timer = setTimeout(() => setReady(true), SETTLE);
    return () => clearTimeout(timer);
  }, []);
  const decide = (decision: Decision) => {
    if (!ready) return;
    setReady(false);
    void answer(session, approval.id, decision).then(() => setReady(true));
  };
  return (
    <div className="approval question" role="group" aria-label="Pony asks a question">
      <header>
        <strong>{question}</strong>
        {approval.agent && <span>asked by {approval.agent}</span>}
        {more > 0 && <span className="more">{more === 1 ? "1 more question" : `${more} more questions`}</span>}
      </header>
      <div className="choices">
        {approval.choices?.map((choice, index) => (
          <button type="button" key={index} disabled={!ready} onClick={() => decide({ type: "answer", text: choice })}>
            <strong>{choice}</strong>
            {explanations[index] && <small>{explanations[index]}</small>}
          </button>
        ))}
      </div>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (text.trim()) decide({ type: "answer", text: text.trim() });
        }}
      >
        <input aria-label="Your own answer" placeholder="Or answer in your own words" value={text} onChange={(event) => setText(event.target.value)} />
        <div className="buttons">
          {text.trim() && (
            <button type="submit" className="primary" disabled={!ready}>
              Answer
            </button>
          )}
          <button type="button" disabled={!ready} onClick={() => decide({ type: "allow" })}>
            Let Pony decide
          </button>
          <button type="button" className="quiet" onClick={() => void send(session, { type: "interrupt" })}>
            Stop working
          </button>
        </div>
      </form>
    </div>
  );
}

export function ApprovalCard({ session, approval, more }: { session: string; approval: Approval; more: number }) {
  const [ready, setReady] = useState(false);
  const [declining, setDeclining] = useState(false);
  const [reason, setReason] = useState("");
  const card = useRef<HTMLDivElement>(null);
  const plan = approval.tool === "present_plan";
  const diff = /^@@ /m.test(approval.detail);
  useEffect(() => {
    const timer = setTimeout(() => setReady(true), SETTLE);
    return () => clearTimeout(timer);
  }, []);
  const decide = (type: "allow" | "allow_for_session") => {
    if (!ready) return;
    setReady(false);
    void answer(session, approval.id, { type }).then(() => setReady(true));
  };
  const decline = () => {
    if (!ready) return;
    setReady(false);
    void answer(session, approval.id, { type: "deny", reason: reason.trim() || null }).then(() => setReady(true));
  };
  // Ctrl+Enter allows once, from anywhere but the field for the reason.
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key !== "Enter" || !(event.ctrlKey || event.metaKey) || event.defaultPrevented) return;
      if (document.activeElement instanceof HTMLTextAreaElement && document.activeElement.value) return;
      event.preventDefault();
      decide("allow");
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  });
  return (
    <div className="approval" ref={card} role="group" aria-label="Pony asks for permission">
      <header>
        <strong>{QUESTIONS[approval.tool] ?? approval.title.replace(/[.?]?$/, "?")}</strong>
        {approval.agent && <span>asked by {approval.agent}</span>}
        {more > 0 && <span className="more">{more === 1 ? "1 more question" : `${more} more questions`}</span>}
      </header>
      {!plan && <p className="reason">{sentence(approval.reason)}</p>}
      {(approval.tool in QUESTIONS || approval.detail !== approval.title) && (
        <div className="detail">
          {plan ? (
            <Markdown text={approval.detail} />
          ) : diff ? (
            splitFiles(approval.detail, approval.title.split(" ").at(-1) ?? "").map((file, index, all) => (
              <Fragment key={index}>
                <div className="detail-title">{all.length > 1 ? file.path : approval.title}</div>
                <Diff patch={file.patch} path={file.path} />
              </Fragment>
            ))
          ) : (
            <pre>{approval.detail}</pre>
          )}
        </div>
      )}
      {declining ? (
        <form
          onSubmit={(event) => {
            event.preventDefault();
            decline();
          }}
        >
          <textarea
            autoFocus
            rows={2}
            aria-label="What Pony should do instead"
            placeholder={plan ? "What should be different?" : "What should Pony do instead? You can leave this empty."}
            value={reason}
            onChange={(event) => setReason(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                event.stopPropagation();
                setDeclining(false);
              } else if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                decline();
              }
            }}
          />
          <div className="buttons">
            <button type="submit" className="primary" disabled={!ready}>
              {plan ? "Keep planning" : "Decline"}
            </button>
            <button type="button" onClick={() => setDeclining(false)}>
              Back
            </button>
          </div>
        </form>
      ) : (
        <div className="buttons">
          <button type="button" className="primary" disabled={!ready} title="Ctrl+Enter" onClick={() => decide("allow")}>
            {plan ? "Approve, ask about changes" : "Allow once"}
          </button>
          {approval.session_scope && (
            <button type="button" disabled={!ready} onClick={() => decide("allow_for_session")}>
              {plan ? "Approve and allow" : "Allow for this session:"} {approval.session_scope}
            </button>
          )}
          <button type="button" disabled={!ready} onClick={() => setDeclining(true)}>
            {plan ? "Keep planning" : "Decline"}
          </button>
          <button type="button" className="quiet" onClick={() => void send(session, { type: "interrupt" })}>
            Stop working
          </button>
        </div>
      )}
    </div>
  );
}

function sentence(text: string): string {
  const start = text.charAt(0).toUpperCase() + text.slice(1);
  return /[.!?]$/.test(start) ? start : `${start}.`;
}
