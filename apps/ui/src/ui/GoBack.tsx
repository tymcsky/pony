import { FileText, History, MessageSquare, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { firstMessage, type SessionView, type Turn, turnOf } from "../session";
import { rewind, useStore } from "../store";
import { IconButton, Menu, type MenuItem } from "./parts";

function choices(session: string, view: SessionView, turn: Turn): MenuItem[] {
  const working = view.workingSince !== null;
  const icon = { size: 15 };
  const noFiles = turn.hasFiles ? undefined : "The files from that time are not kept";
  const go = (files: boolean, conversation: boolean) => () => rewind(session, turn, files, conversation);
  return [
    { heading: working ? "Stop the current work first" : "Go back to before this message" },
    {
      label: "Files and chat",
      hint: noFiles ?? "Also takes back what you changed in the project since then",
      icon: <History {...icon} />,
      disabled: working || !turn.hasFiles,
      onPick: go(true, true),
    },
    {
      label: "Only the files",
      hint: noFiles ?? "The chat stays as it is",
      icon: <FileText {...icon} />,
      disabled: working || !turn.hasFiles,
      onPick: go(true, false),
    },
    {
      label: "Only the chat",
      hint: "The files stay as they are",
      icon: <MessageSquare {...icon} />,
      disabled: working,
      onPick: go(false, true),
    },
  ];
}

/** The button beside a message of the user. */
export function GoBack({ session, message }: { session: string; message: string }) {
  const view = useStore((state) => state.views[session]);
  const turn = view && turnOf(view, message);
  if (!turn) return null;
  const first = firstMessage(view, turn);
  const items = choices(session, view, turn);
  // It was added while Pony worked, and there is no copy of the files from that moment.
  if (first && first.id !== message && view.workingSince === null)
    items[0] = { heading: `Go back to before "${first.text.split("\n")[0]!.slice(0, 40)}", which this belongs to` };
  return <Menu end label="Go back to this message" className="icon copy" button={<History size={14} />} items={items} />;
}

/** All messages of a session that it can go back to, the latest first. */
export function MessageList({ session, view }: { session: string; view: SessionView }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [chosen, setChosen] = useState<string | null>(null);
  const close = () => useStore.setState({ rewinding: false });
  useEffect(() => dialog.current!.showModal(), []);
  const messages = view.turns.flatMap((turn) => {
    const first = firstMessage(view, turn);
    return first ? [{ turn, text: first.text }] : [];
  });
  return (
    <dialog
      ref={dialog}
      className="keys messages"
      aria-label="Go back to a message"
      onClose={close}
      onClick={(event) => event.target === dialog.current && close()}
    >
      <header>
        <h2>Go back to a message</h2>
        <IconButton label="Close" onClick={close}>
          <X size={16} />
        </IconButton>
      </header>
      {messages.length === 0 && <p>There is no message to go back to yet.</p>}
      <ul>
        {messages.toReversed().map(({ turn, text }) => (
          <li key={turn.id}>
            <button type="button" aria-expanded={turn.id === chosen} onClick={() => setChosen(turn.id === chosen ? null : turn.id)}>
              {text || "A picture"}
            </button>
            {turn.id === chosen && (
              <div className="message-choices">
                {choices(session, view, turn).map((item) =>
                  item === "line" || "heading" in item ? null : (
                    <button
                      type="button"
                      key={item.label}
                      title={item.hint}
                      disabled={item.disabled}
                      onClick={() => {
                        close();
                        item.onPick();
                      }}
                    >
                      {item.icon} {item.label}
                    </button>
                  ),
                )}
              </div>
            )}
          </li>
        ))}
      </ul>
    </dialog>
  );
}
