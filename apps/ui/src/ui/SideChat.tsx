import { ArrowUp, Eraser } from "lucide-react";
import { useEffect, useRef } from "react";
import { emptyDraft, endAside, send, setDraft, useStore } from "../store";
import { Markdown } from "./Markdown";
import { Empty, IconButton, PaneHeader } from "./parts";

/** Questions about the work. The answers know the conversation, but it never hears of them. */
export function SideChat({ session, onClose }: { session: string; onClose: () => void }) {
  const key = `${session} aside`;
  const { text } = useStore((state) => state.drafts[key]) ?? emptyDraft;
  const asides = useStore((state) => state.views[session]?.asides);
  const end = useRef<HTMLDivElement>(null);
  const last = asides?.at(-1);
  const busy = last?.state === "working";
  useEffect(() => void end.current?.scrollIntoView({ block: "end" }), [last?.answer, asides?.length]);
  const submit = () => {
    if (!text.trim() || busy) return;
    void send(session, { type: "ask_aside", text: text.trim() });
    setDraft(key, { text: "" });
  };
  return (
    <>
      <PaneHeader onClose={onClose}>
        <strong>Side chat</strong>
        <span className="space" />
        {!!asides?.length && (
          <IconButton label="Forget these questions" onClick={() => endAside(session)}>
            <Eraser size={15} />
          </IconButton>
        )}
      </PaneHeader>
      <div className="pane-body aside-chat">
        {!asides?.length ? (
          <Empty title="Ask while Pony works">
            Pony answers from what it knows about this session. The work goes on, and does not hear of your question.
          </Empty>
        ) : (
          asides.map((aside) => (
            <article key={aside.id}>
              <div className="bubble">{aside.question}</div>
              {aside.answer && aside.state !== "failed" && <Markdown text={aside.answer} />}
              {aside.state === "working" && !aside.answer && (
                <p className="aside-state">
                  <span className="dot working" /> Thinking
                </p>
              )}
              {aside.state === "failed" && <p className="aside-state warn">{aside.answer}</p>}
              {aside.state === "stopped" && <p className="aside-state">Stopped</p>}
            </article>
          ))
        )}
        <div ref={end} />
      </div>
      <form
        className="composer aside-composer"
        onSubmit={(event) => {
          event.preventDefault();
          submit();
        }}
      >
        <textarea
          autoFocus
          rows={1}
          aria-label="Question on the side"
          placeholder="What do you want to know?"
          value={text}
          onChange={({ target }) => setDraft(key, { text: target.value })}
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              // It would stop the work.
              event.preventDefault();
              event.stopPropagation();
              onClose();
            }
            if (event.key !== "Enter" || event.shiftKey || event.nativeEvent.isComposing) return;
            event.preventDefault();
            submit();
          }}
        />
        <button type="submit" className="send" title="Ask (Enter)" aria-label="Ask" disabled={!text.trim() || busy}>
          <ArrowUp size={18} />
        </button>
      </form>
    </>
  );
}
