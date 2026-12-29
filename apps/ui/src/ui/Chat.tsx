import {
  AppWindow,
  ArrowDown,
  Ban,
  Bot,
  ChevronRight,
  CircleAlert,
  Copy,
  FilePenLine,
  FileText,
  FolderInput,
  FoldVertical,
  Globe,
  Info,
  Search,
  SquareTerminal,
  TriangleAlert,
  Undo2,
  Wrench,
} from "lucide-react";
import { Fragment, memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { countLines, splitFiles } from "../diff";
import { type Entry, groupRows, type Row, type SessionView, splitGithub, summarize, type ToolEntry } from "../session";
import { openProjects } from "../projectStore";
import { copy, type Detail, openAgent, useOwnProject, useStore } from "../store";
import { Diff, LineCounts } from "./Diff";
import { FollowUps } from "./FollowUps";
import { GoBack } from "./GoBack";
import { Guard } from "./Guard";
import { Markdown } from "./Markdown";
import { duration, IconButton, shortNumber } from "./parts";
import { FileIcon } from "./Projects";
import { ReviewCard } from "./Review";

/** More output than this is cut in the middle. */
const MAX_OUTPUT = 20_000;

export function Chat({ id, view }: { id: string; view: SessionView }) {
  const detail = useStore((state) => state.detail);
  const isMain = useStore((state) => state.active === id);
  const rows = useMemo(() => groupRows(view.entries), [view.entries]);
  const scroller = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const [following, setFollowing] = useState(true);
  const follow = useRef(true);
  const toEnd = () => {
    const area = scroller.current;
    if (area) area.scrollTop = area.scrollHeight;
  };
  // Stay at the end while the answer grows, unless the user has scrolled up to read.
  useLayoutEffect(() => {
    follow.current = true;
    setFollowing(true);
    toEnd();
    const observer = new ResizeObserver(() => follow.current && toEnd());
    observer.observe(content.current!);
    observer.observe(scroller.current!);
    return () => observer.disconnect();
  }, [id]);
  // What the user just sent should be in view.
  const queued = view.queued.length;
  useEffect(() => {
    if (queued > 0) {
      follow.current = true;
      toEnd();
    }
  }, [queued]);

  return (
    <div className="chat">
      <div
        className="chat-scroll"
        ref={scroller}
        tabIndex={-1}
        onScroll={({ currentTarget: area }) => {
          follow.current = area.scrollHeight - area.scrollTop - area.clientHeight < 40;
          setFollowing(follow.current);
        }}
      >
        <div className="chat-content" ref={content}>
          {rows.map((row, index) => (
            <Guard key={row.id} what="This part of the chat" of={row}>
              <RowView
                row={row}
                session={isMain ? id : undefined}
                detail={detail}
                last={index === rows.length - 1}
                answer={row.kind === "turn" ? answerBefore(rows, index) : undefined}
              />
            </Guard>
          ))}
          {view.queued.map((text, index) => (
            <div className="user queued" key={index}>
              <div className="bubble">{text}</div>
              {view.workingSince && <small>Pony reads this after its current step.</small>}
            </div>
          ))}
          {view.workingSince !== null && view.approvals.length === 0 && (
            <Working since={view.workingSince} activity={view.activity} />
          )}
        </div>
      </div>
      {!following && (
        <button
          type="button"
          className="to-end"
          aria-label="Go to the end"
          onClick={() => {
            follow.current = true;
            toEnd();
          }}
        >
          <ArrowDown size={16} />
        </button>
      )}
    </div>
  );
}

function Bubble({ text }: { text: string }) {
  if (!text.includes("<github>")) return <div className="bubble">{text}</div>;
  return (
    <div className="bubble">
      {splitGithub(text).map((part, index) =>
        part.github ? (
          <details key={index}>
            <summary>{part.text.split("\n")[0]}</summary>
            <pre>{part.text}</pre>
          </details>
        ) : (
          <div key={index}>{part.text}</div>
        ),
      )}
    </div>
  );
}

/** The text that the turn ended with, for the button that copies it. */
function answerBefore(rows: Row[], index: number): string | undefined {
  const row = rows[index - 1];
  return row?.kind === "text" ? row.text : undefined;
}

function CopyButton({ label, text }: { label: string; text: string }) {
  return (
    <IconButton label={label} className="copy" onClick={() => void copy(text)}>
      <Copy size={14} />
    </IconButton>
  );
}

function Working({ since, activity }: { since: number; activity: string }) {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  return (
    <div className="working" role="status">
      <Shoe />
      <span>{activity || "Working"}</span>
      <time aria-hidden>{duration((now - since) / 1000)}</time>
    </div>
  );
}

/** Pony's horseshoe. Its line runs while there is work. */
export function Shoe({ size = 18 }: { size?: number }) {
  return (
    <svg className="shoe" width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
      <path d="M7.500 20C4.500 16.500 3.500 13 4 9.500C4.700 5.500 8 3 12 3s7.300 2.500 8 6.500c.5 3.500-.5 7-3.500 10.500" pathLength={100} />
    </svg>
  );
}

const RowView = memo(
  function RowView({
    row,
    session,
    detail,
    last,
    answer,
  }: {
    row: Row;
    /** Not set in the conversation of an agent, which cannot go back. */
    session?: string;
    detail: Detail;
    last: boolean;
    answer?: string;
  }) {
    switch (row.kind) {
      case "user":
        return (
          <div className="user">
            <div className="bubble-row">
              {session && <GoBack session={session} message={row.id} />}
              <CopyButton label="Copy your message" text={row.text} />
              <Bubble text={row.text} />
            </div>
            {row.images > 0 && <small>{row.images === 1 ? "1 image" : `${row.images} images`}</small>}
            {row.files.length > 0 && <small>{row.files.join(", ")}</small>}
          </div>
        );
      case "text":
        return row.text ? <Markdown text={row.text} /> : null;
      case "reasoning":
        return detail === "normal" ? null : <Reasoning text={row.text} />;
      case "work":
        return <Work steps={row.steps} detail={detail} last={last} />;
      case "tool":
        if (row.tool === "save_artifact") return <Artifact step={row} />;
        // The plan stays in the chat after it was answered.
        return (
          <div className="plan">
            <h3>Plan{row.status === "denied" ? ", not approved" : ""}</h3>
            <Markdown text={String(row.input?.plan ?? row.output)} />
          </div>
        );
      case "review":
        return <ReviewCard {...row} />;
      case "notice":
        return (
          <div className={`notice ${row.level}`}>
            {row.level === "error" ? <CircleAlert size={15} /> : row.level === "warning" ? <TriangleAlert size={15} /> : <Info size={15} />}
            <span>{row.text}</span>
          </div>
        );
      case "compacted":
        return (
          <details className="event">
            <summary>
              <FoldVertical size={15} /> Summarized the conversation to make room
            </summary>
            <Markdown text={row.summary} />
          </details>
        );
      case "merged":
        return (
          <details className="event">
            <summary>
              <FolderInput size={15} />
              {row.conflicts
                ? "The project changed in the same places. Pony puts both together here first, and then you can bring them in"
                : "Brought the changes into the project"}
            </summary>
            <pre>{row.files.join("\n")}</pre>
          </details>
        );
      case "follow_ups":
        return session ? <FollowUps session={session} tasks={row.tasks} /> : null;
      case "restored":
        return (
          <details className="event">
            <summary>
              <Undo2 size={15} />
              {row.text}
            </summary>
            {row.files.length > 0 && <pre>{row.files.join("\n")}</pre>}
          </details>
        );
      case "turn": {
        if (row.status.type === "failed") return null;
        const cost = row.costUsd ? `, $${row.costUsd.toFixed(row.costUsd < 0.1 ? 3 : 2)}` : "";
        return (
          <div className="turn-end">
            {row.status.type === "interrupted" ? "Stopped after" : "Took"} {duration(row.seconds)}
            {cost}
            {answer && <CopyButton label="Copy the answer" text={answer} />}
          </div>
        );
      }
    }
  },
  (before, after) =>
    before.session === after.session &&
    before.detail === after.detail &&
    before.last === after.last &&
    before.answer === after.answer &&
    (before.row === after.row ||
      (before.row.kind === "work" &&
        after.row.kind === "work" &&
        before.row.steps.length === after.row.steps.length &&
        before.row.steps.every((step, index) => step === (after.row as { steps: Entry[] }).steps[index]))),
);

/** Something that Pony saved for the project. */
function Artifact({ step }: { step: ToolEntry }) {
  const project = useOwnProject();
  // The title has the name as it was saved.
  const name = step.title.replace(/^Save /, "");
  const file = project?.files.find((file) => file.by_pony && file.name === name);
  return (
    <div className="artifact">
      <FileIcon name={name} />
      <div>
        <strong className="cut">{name}</strong>
        <small>{file ? `Saved in ${project!.name}` : "This is not in the project any more"}</small>
      </div>
      {file && (
        <button type="button" onClick={() => openProjects(project!.id, file.path)}>
          Open
        </button>
      )}
    </div>
  );
}

function Reasoning({ text }: { text: string }) {
  return text.trim() ? <div className="reasoning">{text.trim()}</div> : null;
}

function Work({ steps, detail, last }: { steps: Entry[]; detail: Detail; last: boolean }) {
  const tools = steps.filter((step): step is ToolEntry => step.kind === "tool");
  const [chosen, setChosen] = useState<boolean | null>(null);
  const open = chosen ?? detail === "verbose";
  const running = tools.findLast((step) => step.status === "running");
  const failed = tools.filter((step) => step.status === "failed").length;
  // Changes and agents are what the user looks for.
  const important = tools.filter((step) => step.diff || step.tool === "agent");
  return (
    <div className={`work ${open ? "open" : ""}`}>
      <button type="button" className="work-summary" aria-expanded={open} onClick={() => setChosen(!open)}>
        <ChevronRight size={15} className="chevron" />
        <span>{running && last && !important.includes(running) ? running.title : summarize(tools)}</span>
        {failed > 0 && <em>{failed === 1 ? "1 failed" : `${failed} failed`}</em>}
      </button>
      {open
        ? steps.map((step) =>
            step.kind === "tool" ? (
              <Step key={step.id} step={step} open={detail === "verbose"} />
            ) : step.kind === "reasoning" && detail !== "normal" ? (
              <Reasoning key={step.id} text={step.text} />
            ) : null,
          )
        : important.map((step) => <Step key={step.id} step={step} open={false} />)}
    </div>
  );
}

function StepIcon({ tool }: { tool: string }) {
  if (tool === "shell") return <SquareTerminal size={15} />;
  if (tool === "agent") return <Bot size={15} />;
  if (["edit_file", "write_file", "rename", "move_code"].includes(tool)) return <FilePenLine size={15} />;
  if (tool === "read_file") return <FileText size={15} />;
  if (["glob", "grep"].includes(tool)) return <Search size={15} />;
  if (["open_app", "use_app"].includes(tool)) return <AppWindow size={15} />;
  if (tool.startsWith("web_")) return <Globe size={15} />;
  return <Wrench size={15} />;
}

function Step({ step, open }: { step: ToolEntry; open: boolean }) {
  const [shown, setShown] = useState(open);
  const counts = useMemo(() => (step.diff ? countLines(step.diff) : null), [step.diff]);
  const status = { running: "", succeeded: "", failed: "Failed", denied: "Declined", cancelled: "Stopped" }[step.status];
  return (
    <div className={`step ${step.status}`}>
      <button type="button" aria-expanded={shown} data-file={step.input?.path} onClick={() => setShown(!shown)}>
        {step.status === "denied" ? <Ban size={15} /> : <StepIcon tool={step.tool} />}
        <span className={step.tool === "shell" ? "mono" : ""}>{step.title}</span>
        {counts && <LineCounts {...counts} />}
        {status && <em>{status}</em>}
        {step.status === "running" && <Shoe size={14} />}
      </button>
      {shown && <StepBody step={step} />}
    </div>
  );
}

function OpenAgent({ name }: { name: string }) {
  const agent = useStore((state) => state.active && state.views[state.active]?.agents.find((one) => one.name === name));
  if (!agent) return null;
  return (
    <button type="button" className="open-agent" onClick={() => openAgent(agent.id)}>
      Open its conversation
    </button>
  );
}

function StepBody({ step }: { step: ToolEntry }) {
  const path = String(step.input?.path ?? "");
  if (step.diff && step.status !== "failed") {
    return splitFiles(step.diff, path).map((file, index, all) => (
      <Fragment key={index}>
        {all.length > 1 && <div className="detail-title">{file.path}</div>}
        <Diff patch={file.patch} path={file.path} />
      </Fragment>
    ));
  }
  const command = step.tool === "shell" ? String(step.input?.command ?? "") : "";
  const { output } = step;
  const agent = ["agent", "message_agent"].includes(step.tool) ? String(step.input?.name ?? "") : "";
  const cut = output.length - MAX_OUTPUT;
  const text =
    cut > 0
      ? `${output.slice(0, MAX_OUTPUT / 2)}\n\n[${shortNumber(cut)} characters are not shown]\n\n${output.slice(-MAX_OUTPUT / 2)}`
      : output;
  return (
    <div className="output">
      {agent && <OpenAgent name={agent} />}
      {command && command !== step.title && <pre className="command">{command}</pre>}
      <pre>{text || (step.status === "running" ? "No output yet" : "No output")}</pre>
    </div>
  );
}
