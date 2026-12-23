// The findings of a review: a card in the chat, and the list beside it.
import { Check, ChevronRight, SearchCheck, X } from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { SessionInfo } from "../api";
import { currentLine, type Finding, isOpen, keyOf, nextOpen, placeText } from "../review";
import { latestReview, type ReviewEntry } from "../session";
import { askAbout, call, findFile, fixFindings, markFinding, openFile, openReview, placeOf, useStore } from "../store";
import { highlightLines, languageOf } from "./highlight";
import { Markdown } from "./Markdown";
import { Empty, PaneHeader } from "./parts";

/** How many findings the chat shows. The list beside it has all of them. */
const IN_CHAT = 6;
/** How many lines are shown above and below the one of a finding. */
const AROUND = 3;

const MARKS = { open: "", sent: "Sent to Pony", dismissed: "Dismissed" };
const count = (findings: Finding[]) => (findings.length === 1 ? "1 finding" : `${findings.length} findings`);

export function leftText(findings: Finding[]): string {
  const left = findings.filter(isOpen).length;
  if (left === 0) return "all handled";
  return left === findings.length ? "" : `${left} left`;
}

function Head({ finding }: { finding: Finding }) {
  return (
    <>
      <span className={`severity ${finding.severity}`}>{finding.severity}</span>
      <span className="finding-title">
        {finding.title}
        {finding.path && <small>{placeText(finding)}</small>}
      </span>
      {finding.mark !== "open" && (
        <em>
          {finding.mark === "sent" ? <Check size={13} /> : <X size={13} />} {MARKS[finding.mark]}
        </em>
      )}
    </>
  );
}

/** What the chat shows. */
export function ReviewCard({ id, findings }: ReviewEntry) {
  if (findings.length === 0)
    return (
      <div className="notice">
        <Check size={15} />
        <span>The review found nothing to fix.</span>
      </div>
    );
  const first = findings.find(isOpen) ?? findings[0]!;
  return (
    <section className="review-card" aria-label="Findings of the review">
      <header>
        <SearchCheck size={16} />
        <strong>{count(findings)}</strong>
        <small>{leftText(findings)}</small>
        <span className="space" />
        <button type="button" onClick={() => openReview(id, keyOf(first))}>
          Go through them
        </button>
      </header>
      {findings.slice(0, IN_CHAT).map((finding) => (
        <button type="button" key={keyOf(finding)} className={`finding-head ${finding.mark}`} onClick={() => openReview(id, keyOf(finding))}>
          <Head finding={finding} />
        </button>
      ))}
      {findings.length > IN_CHAT && (
        <button type="button" className="finding-head" onClick={() => openReview(id, keyOf(first))}>
          {findings.length - IN_CHAT} more
        </button>
      )}
    </section>
  );
}

/** The list beside the chat. One finding at a time is open. */
export function ReviewPane({ onClose }: { onClose: () => void }) {
  const session = useStore((state) => (state.active ? state.sessions[state.active] : undefined));
  const id = session?.session_id ?? "";
  const entries = useStore((state) => state.views[id]?.entries);
  const chosen = useStore((state) => state.openReview);
  const open = useStore((state) => state.openFinding);
  const list = useRef<HTMLDivElement>(null);
  const review = useMemo(
    () => entries?.find((entry): entry is ReviewEntry => entry.kind === "review" && entry.id === chosen) ?? latestReview(entries ?? []),
    [entries, chosen],
  );
  const findings = review?.findings ?? [];
  const left = findings.filter(isOpen);
  useEffect(() => {
    list.current?.querySelector('[aria-expanded="true"]')?.scrollIntoView({ block: "nearest" });
  }, [open]);
  /** Goes on to the next one, also for someone who uses the keyboard. */
  const goOn = (finding: Finding) => {
    const next = nextOpen(findings, keyOf(finding));
    useStore.setState({ openFinding: next ? keyOf(next) : null });
    const at = next ? findings.indexOf(next) : findings.indexOf(finding);
    list.current?.querySelectorAll<HTMLElement>(".finding > button")[at]?.focus();
  };
  return (
    <>
      <PaneHeader onClose={onClose}>
        <strong>Review</strong>
        {findings.length > 0 && <small className="review-left">{[count(findings), leftText(findings)].filter(Boolean).join(", ")}</small>}
        <span className="space" />
        {left.length > 1 && (
          <button type="button" onClick={() => void fixFindings(id, left)}>
            {left.length === findings.length ? `Fix all ${left.length}` : `Fix the other ${left.length}`}
          </button>
        )}
      </PaneHeader>
      <div className="pane-body" ref={list}>
        {!session || !review ? (
          <Empty title="No review yet">Write /review, and what Pony finds appears here.</Empty>
        ) : findings.length === 0 ? (
          <Empty title="Nothing found">The review found nothing to fix.</Empty>
        ) : (
          findings.map((finding) => {
            const key = keyOf(finding);
            return (
              <section className={`finding ${finding.mark}`} key={key}>
                <button
                  type="button"
                  className="finding-head"
                  aria-expanded={open === key}
                  onClick={() => useStore.setState({ openFinding: open === key ? null : key })}
                >
                  <ChevronRight size={14} className="chevron" />
                  <Head finding={finding} />
                </button>
                {open === key && <FindingBody session={session} finding={finding} goOn={() => goOn(finding)} />}
              </section>
            );
          })
        )}
      </div>
    </>
  );
}

function FindingBody({ session, finding, goOn }: { session: SessionInfo; finding: Finding; goOn: () => void }) {
  const id = session.session_id;
  const [sending, setSending] = useState(false);
  return (
    <div className="finding-body">
      <Markdown text={finding.detail} />
      {finding.path && <Code cwd={placeOf(session)} finding={finding} />}
      <div className="buttons">
        {finding.mark === "open" ? (
          <>
            <button
              type="button"
              className="primary"
              disabled={sending}
              onClick={async () => {
                setSending(true);
                const sent = await fixFindings(id, [finding]);
                setSending(false);
                if (sent) goOn();
              }}
            >
              Fix
            </button>
            <button
              type="button"
              onClick={() => {
                markFinding(id, finding, "dismissed");
                goOn();
              }}
            >
              Dismiss
            </button>
          </>
        ) : (
          <button type="button" onClick={() => markFinding(id, finding, "open")}>
            Open again
          </button>
        )}
        <button type="button" className="quiet" onClick={() => askAbout(id, finding)}>
          Ask about it
        </button>
      </div>
    </div>
  );
}

/** The lines around a finding, as the file is now. */
function Code({ cwd, finding }: { cwd: string; finding: Finding }) {
  const [file, setFile] = useState<{ path: string; text: string } | null>();
  // The agent may have changed the file.
  const changes = useStore((state) => state.changes[cwd]);
  const named = finding.path!;
  useEffect(() => {
    let current = true;
    void (async () => {
      const path = await findFile(cwd, named);
      const text = await call("workspace/read", { cwd, path }).then((content) => content.text, () => null);
      if (current) setFile(text == null ? null : { path, text: text.replace(/\r\n/g, "\n") });
    })();
    return () => {
      current = false;
    };
  }, [cwd, named, changes]);
  const lines = useMemo(() => file && highlightLines(file.text, languageOf(file.path)), [file]);
  const line = useMemo(() => file && currentLine(file.text.split("\n"), finding), [file, finding]);
  if (file === undefined) return null;
  const from = Math.max(0, (line ?? 0) - 1 - AROUND);
  return (
    <figure className="finding-code">
      <button type="button" className="link" data-file={file?.path ?? named} data-line={line ?? finding.line} title="Open the file" onClick={() => void openFile(named, line ?? finding.line)}>
        {named}
        {line ? `:${line}` : ""}
      </button>
      {!file ? (
        <p>This file cannot be shown. It may have been moved or removed.</p>
      ) : line ? (
        <div className="source">
          <table>
            <tbody>
              {lines!.slice(from, line + AROUND).map((html, index) => (
                <tr key={from + index} className={from + index + 1 === line ? "at-line" : undefined}>
                  <td className="number">{from + index + 1}</td>
                  <td className="line" dangerouslySetInnerHTML={{ __html: html || " " }} />
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        finding.code && <p>The line that the review names is not in the file any more.</p>
      )}
    </figure>
  );
}
