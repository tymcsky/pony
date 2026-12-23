import { Plus, Trash2 } from "lucide-react";
import { Fragment, memo, useMemo, useState } from "react";
import { type Comment, type DiffLine, parseDiff } from "../diff";
import { addComment, removeComment, sendComments } from "../store";
import { highlightLines, languageOf } from "./highlight";
import { IconButton } from "./parts";

interface Props {
  patch: string;
  path: string;
  /** The project whose review the comments belong to. Without it there are none. */
  cwd?: string;
  comments?: Comment[];
}

const NONE: Comment[] = [];

export const Diff = memo(function Diff({ patch, path, cwd, comments = NONE }: Props) {
  const [writing, setWriting] = useState<string | null>(null);
  const hunks = useMemo(() => {
    const language = languageOf(path);
    return parseDiff(patch).map((hunk) => {
      // Both versions are colored on their own, so that neither confuses the other.
      const color = (skip: DiffLine["kind"]) => {
        const lines = hunk.lines.filter(({ kind }) => kind !== skip && kind !== "note");
        const html = highlightLines(lines.map(({ text }) => text).join("\n"), language);
        return new Map(lines.map((line, index) => [line, html[index] ?? ""]));
      };
      const [before, after] = [color("added"), color("removed")];
      // A removed line is not in the file any more, so the one above it counts.
      let now = 1;
      const lines = hunk.lines.map((line) => ({
        ...line,
        now: (now = line.new ?? now),
        html: (line.kind === "removed" ? before : after).get(line) ?? "",
      }));
      return { ...hunk, lines };
    });
  }, [patch, path]);

  return (
    <div className="diff">
      <table>
        <tbody>
          {hunks.map((hunk, index) => (
            <Fragment key={index}>
              {(index > 0 || hunk.header) && (
                <tr className="hunk">
                  <td colSpan={3}>{hunk.header || " "}</td>
                </tr>
              )}
              {hunk.lines.map((line, at) => {
                if (line.kind === "note")
                  return (
                    <tr key={at} className="note">
                      <td colSpan={3}>{line.text}</td>
                    </tr>
                  );
                const removed = line.kind === "removed";
                const number = (removed ? line.old : line.new) ?? 0;
                const key = `${removed ? "-" : "+"}${number}`;
                const own = comments.filter((c) => c.line === number && c.removed === removed);
                return (
                  <Fragment key={at}>
                    <tr className={line.kind} data-file={path} data-line={line.now}>
                      <td className="number">{line.old}</td>
                      <td className="number">
                        {line.new}
                        {cwd && (
                          <button
                            type="button"
                            className="add-comment"
                            aria-label={`Comment on line ${number}`}
                            onClick={() => setWriting(key)}
                          >
                            <Plus size={13} />
                          </button>
                        )}
                      </td>
                      <td className="line" dangerouslySetInnerHTML={{ __html: line.html || " " }} />
                    </tr>
                    {cwd && (own.length > 0 || writing === key) && (
                      <tr className="comments">
                        <td colSpan={3}>
                          {own.map((comment) => (
                            <div className="comment" key={comment.id}>
                              <p>{comment.text}</p>
                              <IconButton label="Delete the comment" onClick={() => removeComment(cwd, comment.id)}>
                                <Trash2 size={14} />
                              </IconButton>
                            </div>
                          ))}
                          {writing === key && (
                            <CommentForm
                              onCancel={() => setWriting(null)}
                              onSave={(text) => {
                                const id = crypto.randomUUID();
                                addComment(cwd, { id, path, line: number, removed, code: line.text, text });
                                setWriting(null);
                              }}
                              onSend={() => void sendComments(cwd)}
                            />
                          )}
                        </td>
                      </tr>
                    )}
                  </Fragment>
                );
              })}
            </Fragment>
          ))}
        </tbody>
      </table>
    </div>
  );
});

function CommentForm({
  onSave,
  onSend,
  onCancel,
}: {
  onSave: (text: string) => void;
  onSend: () => void;
  onCancel: () => void;
}) {
  const [text, setText] = useState("");
  const save = () => text.trim() && onSave(text.trim());
  return (
    <form
      className="comment-form"
      onSubmit={(event) => {
        event.preventDefault();
        save();
      }}
    >
      <textarea
        autoFocus
        rows={2}
        aria-label="Comment"
        placeholder="What should change here?"
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Escape") {
            event.stopPropagation();
            onCancel();
          }
          if (event.key !== "Enter" || event.shiftKey) return;
          event.preventDefault();
          event.stopPropagation();
          save();
          if (event.ctrlKey || event.metaKey) onSend();
        }}
      />
      <div>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
        <button type="submit" className="primary" disabled={!text.trim()}>
          Add comment
        </button>
      </div>
    </form>
  );
}

export function LineCounts({ added, removed }: { added: number; removed: number }) {
  return (
    <span className="counts">
      <ins>+{added}</ins> <del>−{removed}</del>
    </span>
  );
}
