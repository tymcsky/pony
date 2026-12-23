import { X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { ContextUse } from "../api";
import { call, describeError, send, useStore } from "../store";
import { IconButton, shortNumber } from "./parts";

/** What fills the context of the session, by category. `/context` opens it. */
export function ContextDialog() {
  const id = useStore((state) => (state.contextOpen ? state.active : null));
  return id ? <Shown key={id} id={id} /> : null;
}

function Shown({ id }: { id: string }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [context, setContext] = useState<ContextUse>();
  const [problem, setProblem] = useState("");
  const used = useStore((state) => state.views[id]?.contextUsed);
  // Also when only its agents still work, Pony cannot do this.
  const idle = useStore((state) => state.sessions[id]?.state === "idle" && state.views[id]?.workingSince == null);
  useEffect(() => dialog.current?.showModal(), []);
  // It grows while Pony works.
  useEffect(() => {
    let current = true;
    call("sessions/context", { session_id: id }).then(
      (context) => current && setContext(context),
      (error) => current && setProblem(describeError(error)),
    );
    return () => {
      current = false;
    };
  }, [id, used]);
  const close = () => dialog.current?.close();
  // Without a limit, the bars show the shares of what is used.
  const whole = Math.max(context?.limit ?? context?.used ?? 1, 1);
  const free = context?.limit ? Math.max(context.limit - context.used, 0) : null;
  const row = (name: string, tokens: number) => (
    <li key={name} className={name === "Free" ? "free" : ""}>
      <span>{name}</span>
      <span>{shortNumber(tokens)}</span>
      <i style={{ width: `${Math.min((tokens / whole) * 100, 100)}%` }} />
    </li>
  );
  return (
    <dialog
      ref={dialog}
      className="keys context-parts"
      aria-label="What fills the context"
      onClose={() => useStore.setState({ contextOpen: false })}
      onClick={(event) => event.target === dialog.current && close()}
    >
      <header>
        <h2>What fills the context</h2>
        <IconButton label="Close" onClick={close}>
          <X size={16} />
        </IconButton>
      </header>
      {problem && <p role="alert">{problem}</p>}
      {context && (
        <>
          <p>
            {shortNumber(context.used)}
            {context.limit ? ` of ${shortNumber(context.limit)}` : ""} tokens. The parts are estimates.
          </p>
          <ul>
            {context.parts.map(({ name, tokens }) => row(name, tokens))}
            {free !== null && row("Free", free)}
          </ul>
          <p>
            {context.limit
              ? "Pony makes room by itself before this is full. It drops old results first, and then replaces the conversation with a summary."
              : "Pony does not know how much this model can take, so it makes room once the server refuses a request. You can set the limit in the settings of the model."}
          </p>
          {idle && context.used > 0 && (
            <button
              type="button"
              onClick={() => {
                void send(id, { type: "compact" });
                close();
              }}
            >
              Summarize now
            </button>
          )}
        </>
      )}
    </dialog>
  );
}
