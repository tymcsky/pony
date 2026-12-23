import {
  ChevronRight,
  ExternalLink,
  File as FileIcon,
  Folder,
  FolderOpen,
  MessageSquareText,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Search,
  Server,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";
import type { FileChange, FileContent, FileEntry, Launch, Scope } from "../api";
import { isPhone } from "../platform";
import { countLines, firstChange } from "../diff";
import {
  attempt,
  bringBack,
  call,
  closeTerminal,
  describeError,
  openTerminal,
  type Pane,
  refreshChanges,
  sendComments,
  toast,
  useFolder,
  useStore,
} from "../store";
import { TasksPane } from "./Activity";
import { Diff, LineCounts } from "./Diff";
import { highlightLines, languageOf } from "./highlight";
import { openUrl } from "./Markdown";
import { EditorButton, EditorIcon } from "./Editor";
import { Empty, IconButton, Menu, PaneHeader } from "./parts";
import { Pull } from "./Pull";
import { ReviewPane } from "./Review";
import { SideChat } from "./SideChat";
import { TerminalView } from "./TerminalView";

const close = () => useStore.setState({ pane: null });

export function SidePanel({ pane }: { pane: Pane }) {
  const cwd = useFolder();
  const active = useStore((state) => state.active);
  if (pane === "tasks")
    return (
      <>
        <PaneHeader onClose={close}>
          <strong>Tasks</strong>
          <span className="space" />
        </PaneHeader>
        <TasksPane />
      </>
    );
  if (pane === "review") return <ReviewPane onClose={close} key={active} />;
  if (!cwd)
    return (
      <>
        <PaneHeader onClose={close}>
          <span className="space" />
        </PaneHeader>
        <Empty title="No project yet">Choose a folder below the message first.</Empty>
      </>
    );
  if (pane === "aside")
    return active ? (
      <SideChat session={active} onClose={close} key={active} />
    ) : (
      <>
        <PaneHeader onClose={close}>
          <strong>Side chat</strong>
        </PaneHeader>
        <Empty title="No session yet">Once Pony works on something, you can ask about it here.</Empty>
      </>
    );
  switch (pane) {
    case "changes":
      return <ChangesPane cwd={cwd} key={cwd} />;
    case "terminal":
      return <TerminalPane cwd={cwd} key={cwd} />;
    case "browser":
      return <BrowserPane cwd={cwd} key={cwd} />;
    case "files":
      return <FilesPane cwd={cwd} key={cwd} />;
  }
}

const NONE: never[] = [];

function ChangesPane({ cwd }: { cwd: string }) {
  const changes = useStore((state) => state.changes[cwd]);
  const comments = useStore((state) => state.comments[cwd]) ?? NONE;
  const scope = useStore((state) => state.scope);
  const session = useStore((state) => (state.active ? state.sessions[state.active] : undefined));
  const wanted = useStore((state) => state.openChange);
  const entries = useStore((state) => (state.active ? state.views[state.active]?.entries : undefined));
  const [closed, setClosed] = useState<Record<string, boolean>>({});
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => void refreshChanges(cwd), [cwd, scope]);
  useEffect(() => {
    if (!wanted) return;
    setClosed((all) => ({ ...all, [wanted]: false }));
    const files = [...(list.current?.querySelectorAll<HTMLElement>("[data-path]") ?? [])];
    files.find((file) => file.dataset.path === wanted)?.scrollIntoView({ block: "start" });
    useStore.setState({ openChange: null });
  }, [wanted]);

  // Without Git, the edits of the session are all that is known.
  const own = useMemo((): FileChange[] => {
    if (!changes || changes.repository) return [];
    return (entries ?? []).flatMap((entry) =>
      entry.kind === "tool" && entry.diff && entry.status === "succeeded"
        ? [{ path: String(entry.input?.path), status: "modified", binary: false, patch: entry.diff, ...countLines(entry.diff) } as const]
        : [],
    );
  }, [changes, entries]);
  const files = changes?.repository ? changes.files : own;
  const total = files.reduce((sum, f) => ({ added: sum.added + f.added, removed: sum.removed + f.removed }), { added: 0, removed: 0 });
  const scopes: Record<Scope, string> = {
    uncommitted: "Not committed",
    branch: `Whole branch, compared with ${changes?.base ?? "main"}`,
  };
  return (
    <>
      <PaneHeader onClose={close}>
        {changes?.repository && changes.base ? (
          <Menu
            label="What to compare"
            className="control"
            button={scope === "branch" ? "Whole branch" : "Not committed"}
            items={(Object.keys(scopes) as Scope[]).map((value) => ({
              label: scopes[value],
              checked: scope === value,
              onPick: () => useStore.setState({ scope: value }),
            }))}
          />
        ) : (
          <strong>{changes && !changes.repository ? "Edits in this session" : "Changes"}</strong>
        )}
        {files.length > 0 && <LineCounts {...total} />}
        <span className="space" />
        {session?.copy && session.state === "idle" && (
          <button
            type="button"
            title="Bring the changes from this copy into the project (/merge)"
            onClick={() => bringBack(session.session_id)}
          >
            Bring into the project
          </button>
        )}
        <IconButton label="Look again" onClick={() => void refreshChanges(cwd)}>
          <RefreshCw size={15} />
        </IconButton>
      </PaneHeader>
      <div className="pane-body" ref={list}>
        {session && <Pull session={session} busy={session.state !== "idle"} hasChanges={files.length > 0} />}
        {!changes ? null : files.length === 0 ? (
          <Empty title="No changes">
            {scope === "branch" ? "This branch has nothing that the main one lacks." : "Changes appear here as Pony makes them."}
          </Empty>
        ) : (
          files.map((file, index) => {
            const large = file.added + file.removed > 600;
            const shut = closed[file.path] ?? large;
            const slash = file.path.lastIndexOf("/") + 1;
            return (
              <section className="change" key={`${file.path}${index}`} data-path={file.path}>
                <div className="change-bar">
                  <button
                    type="button"
                    className="change-head"
                    data-line={file.patch ? firstChange(file.patch) : undefined}
                    data-file={file.path}
                    aria-expanded={!shut}
                    onClick={() => setClosed({ ...closed, [file.path]: !shut })}
                  >
                    <ChevronRight size={14} className="chevron" />
                    <span className="path" title={file.old_path ? `${file.old_path} is now ${file.path}` : file.path}>
                      <bdi>
                        <span>{file.path.slice(0, slash)}</span>
                        {file.path.slice(slash)}
                      </bdi>
                    </span>
                    {file.status !== "modified" && <em>{file.status}</em>}
                    <LineCounts added={file.added} removed={file.removed} />
                  </button>
                  {file.status !== "deleted" && <EditorIcon path={file.path} patch={file.patch} />}
                </div>
                {!shut &&
                  (file.patch ? (
                    <Diff
                      patch={file.patch}
                      path={file.path}
                      cwd={cwd}
                      comments={comments.filter((comment) => comment.path === file.path)}
                    />
                  ) : (
                    <p className="no-patch">
                      {file.binary ? "This file is not text." : file.patch === "" ? "The text is the same." : "This change is too long to show."}
                    </p>
                  ))}
              </section>
            );
          })
        )}
        {!!changes?.omitted && <p className="no-patch">{changes.omitted} more new files are not shown.</p>}
      </div>
      {comments.length > 0 && (
        <footer className="pane-footer">
          <MessageSquareText size={15} />
          {comments.length === 1 ? "1 comment" : `${comments.length} comments`}
          <span className="space" />
          <button type="button" className="primary" title="Ctrl+Enter" onClick={() => void sendComments(cwd)}>
            Send to Pony
          </button>
        </footer>
      )}
    </>
  );
}

function TerminalPane({ cwd }: { cwd: string }) {
  const all = useStore((state) => state.terminals);
  const terminals = all.filter((terminal) => terminal.cwd === cwd);
  const chosen = useStore((state) => state.terminal[cwd]);
  const active = terminals.find((t) => t.terminal_id === chosen) ?? terminals.at(-1);
  const started = useRef(false);
  useEffect(() => {
    // Someone who opens this wants to type.
    if (terminals.length === 0 && !started.current) void openTerminal(cwd);
    started.current = true;
  }, []);
  return (
    <>
      <PaneHeader onClose={close}>
        <div className="tabs" role="tablist">
          {terminals.map(({ terminal_id: id, title, ended }) => (
            <div key={id} className={`tab ${id === active?.terminal_id ? "active" : ""}`}>
              <button
                type="button"
                role="tab"
                aria-selected={id === active?.terminal_id}
                onClick={() => useStore.setState((state) => ({ terminal: { ...state.terminal, [cwd]: id } }))}
              >
                {title}
                {ended !== undefined && <small> ended</small>}
              </button>
              <IconButton label={`Close ${title}`} onClick={() => closeTerminal(id)}>
                <X size={13} />
              </IconButton>
            </div>
          ))}
          <IconButton label="New terminal" onClick={() => void openTerminal(cwd)}>
            <Plus size={15} />
          </IconButton>
        </div>
      </PaneHeader>
      {active ? (
        <TerminalView key={active.terminal_id} terminal={active} />
      ) : (
        <Empty title="No terminal is open">Open one with the plus sign.</Empty>
      )}
    </>
  );
}

function useLaunches(cwd: string): [Launch[], () => void] {
  const [launches, setLaunches] = useState<Launch[]>([]);
  const load = () => void attempt(async () => setLaunches(await call("workspace/launches", { cwd })));
  useEffect(load, [cwd]);
  return [launches, load];
}

function BrowserPane({ cwd }: { cwd: string }) {
  const url = useStore((state) => state.browserUrl[cwd]) ?? "";
  const found = useStore((state) => state.foundUrls[cwd]) ?? NONE;
  const terminals = useStore((state) => state.terminals);
  const [typed, setTyped] = useState(url);
  const [round, setRound] = useState(0);
  const [launches, reload] = useLaunches(cwd);
  // The server that was just started, until its address is known.
  const [expected, setExpected] = useState<Launch | null>(null);
  const known = useRef(found);
  const go = (next: string) => {
    const address = normalize(next);
    if (!address) return toast("Only pages on this computer open here, such as localhost:3000.", true);
    setTyped(address);
    useStore.setState((state) => ({ browserUrl: { ...state.browserUrl, [cwd]: address } }));
    setRound((count) => count + 1);
  };
  useEffect(() => setTyped(url), [url]);
  useEffect(() => {
    const fresh = found.find((address) => !known.current.includes(address));
    if (!expected || !fresh) return;
    setExpected(null);
    go(expected.url ?? fresh);
  }, [found, expected]);
  const start = (launch: Launch) => {
    known.current = [];
    useStore.setState((state) => ({ foundUrls: { ...state.foundUrls, [cwd]: [] } }));
    setExpected(launch);
    void openTerminal(cwd, { title: launch.name, command: launch.command, folder: launch.cwd });
  };
  const line = ({ command }: Launch) => [command.program, ...command.args].join(" ");
  const running = (launch: Launch) =>
    terminals.find((t) => t.cwd === cwd && t.title === launch.name && t.ended === undefined);
  return (
    <>
      <PaneHeader onClose={close}>
        <IconButton label="Load again" disabled={!url} onClick={() => setRound(round + 1)}>
          <RotateCw size={15} />
        </IconButton>
        <form
          className="address"
          onSubmit={(event) => {
            event.preventDefault();
            go(typed);
          }}
        >
          <input
            aria-label="Address"
            placeholder="localhost:3000"
            list="found-addresses"
            value={typed}
            onChange={(event) => setTyped(event.target.value)}
          />
          <datalist id="found-addresses">
            {found.map((address) => (
              <option key={address} value={address} />
            ))}
          </datalist>
        </form>
        <Menu
          end
          label="Dev servers"
          className="icon"
          button={<Server size={15} />}
          items={
            launches.length === 0
              ? [{ label: "No dev server found", hint: "Add one to .pony/launch.json", disabled: true, onPick: () => {} }]
              : launches.map((launch) => {
                  const own = running(launch);
                  return {
                    label: own ? `Stop ${launch.name}` : `Start ${launch.name}`,
                    hint: line(launch),
                    onPick: () => (own ? closeTerminal(own.terminal_id) : start(launch)),
                  };
                })
          }
        />
        <IconButton label="Open in your browser" disabled={!url} onClick={() => openUrl(url)}>
          <ExternalLink size={15} />
        </IconButton>
      </PaneHeader>
      {url ? (
        <iframe
          key={`${url} ${round}`}
          className="preview"
          title="Preview"
          src={url}
          sandbox="allow-scripts allow-same-origin allow-forms allow-modals allow-popups allow-downloads"
          referrerPolicy="no-referrer"
        />
      ) : (
        <div className="start-server">
          <Empty title={expected ? `Starting ${expected.name}` : "Preview your app"}>
            {expected
              ? "The page opens once the server prints its address."
              : launches.length > 0
                ? "Start a dev server, or type the address of one that runs already."
                : "Type the address of a dev server on this computer. Pony also finds the ones in .pony/launch.json and package.json."}
          </Empty>
          {expected ? (
            <button type="button" onClick={() => useStore.setState({ pane: "terminal" })}>
              Show its output
            </button>
          ) : (
            <>
              {found.map((address) => (
                <button type="button" key={address} onClick={() => go(address)}>
                  Open {address}
                </button>
              ))}
              {launches.map((launch) => (
                <button type="button" key={launch.name} onClick={() => start(launch)}>
                  <Play size={14} /> {launch.name} <code>{line(launch)}</code>
                </button>
              ))}
              {launches.length === 0 && (
                <button type="button" onClick={reload}>
                  <RefreshCw size={14} /> Look again
                </button>
              )}
            </>
          )}
        </div>
      )}
    </>
  );
}

/** Accepts addresses on this computer only. */
export function normalize(typed: string): string | null {
  const text = typed.trim();
  if (!text) return null;
  try {
    const url = new URL(/^https?:\/\//i.test(text) ? text : `http://${text}`);
    const local = ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname) || url.hostname.endsWith(".localhost");
    return local ? url.href : null;
  } catch {
    return null;
  }
}

function FilesPane({ cwd }: { cwd: string }) {
  const path = useStore((state) => state.openFile);
  const [query, setQuery] = useState("");
  const [found, setFound] = useState<string[]>([]);
  useEffect(() => {
    if (!query.trim()) return setFound([]);
    let current = true;
    const timer = setTimeout(async () => {
      const paths = await call("workspace/find", { cwd, query }).catch(() => []);
      if (current) setFound(paths);
    }, 120);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [cwd, query]);
  const open = (openFile: string | null) => useStore.setState({ openFile, openLine: null });
  if (path) return <FileView key={path} cwd={cwd} path={path} onBack={() => open(null)} />;
  return (
    <>
      <PaneHeader onClose={close}>
        <label className="search">
          <Search size={14} />
          <input
            type="search"
            aria-label="Find a file"
            placeholder="Find a file"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>
      </PaneHeader>
      <div className="pane-body tree">
        {query.trim() ? (
          found.length === 0 ? (
            <Empty title="No file matches" />
          ) : (
            found.map((file) => (
              <button type="button" key={file} data-file={file} onClick={() => open(file)}>
                <FileIcon size={14} /> {file}
              </button>
            ))
          )
        ) : (
          <FolderView cwd={cwd} path="" depth={0} onOpen={open} />
        )}
      </div>
    </>
  );
}

function FolderView({ cwd, path, depth, onOpen }: { cwd: string; path: string; depth: number; onOpen: (path: string) => void }) {
  const [entries, setEntries] = useState<FileEntry[] | null>(null);
  const [open, setOpen] = useState<Record<string, boolean>>({});
  // New files show up when the changes do.
  const changes = useStore((state) => state.changes[cwd]);
  useEffect(() => {
    void attempt(async () => setEntries(await call("workspace/list", { cwd, path })));
  }, [cwd, path, changes]);
  if (entries?.length === 0) return <p style={{ paddingLeft: 12 + depth * 16 }}>Empty</p>;
  return entries?.map((entry) => (
    <div key={entry.path}>
      <button
        type="button"
        className={entry.ignored ? "ignored" : ""}
        data-file={entry.is_folder ? undefined : entry.path}
        style={{ paddingLeft: 12 + depth * 16 }}
        aria-expanded={entry.is_folder ? !!open[entry.path] : undefined}
        onClick={() => (entry.is_folder ? setOpen({ ...open, [entry.path]: !open[entry.path] }) : onOpen(entry.path))}
      >
        {!entry.is_folder ? <FileIcon size={14} /> : open[entry.path] ? <FolderOpen size={14} /> : <Folder size={14} />}
        {entry.name}
      </button>
      {entry.is_folder && open[entry.path] && <FolderView cwd={cwd} path={entry.path} depth={depth + 1} onOpen={onOpen} />}
    </div>
  ));
}

/** What the user has written and not saved. It stays while they look at something else. */
const unsaved = new Map<string, { file: FileContent; text: string }>();

function FileView({ cwd, path, onBack }: { cwd: string; path: string; onBack: () => void }) {
  const key = `${cwd}\n${path}`;
  const [file, setFile] = useState<FileContent | null>(unsaved.get(key)?.file ?? null);
  const [error, setError] = useState("");
  const [edited, setEdited] = useState<string | null>(unsaved.get(key)?.text ?? null);
  const isEdited = edited !== null;
  useEffect(() => {
    if (file && edited !== null) unsaved.set(key, { file, text: edited });
    else if (edited === null) unsaved.delete(key);
  }, [key, file, edited]);
  const changes = useStore((state) => state.changes[cwd]);
  useEffect(() => {
    // Never replace what the user is writing.
    if (isEdited) return;
    let current = true;
    call("workspace/read", { cwd, path }).then(
      (read) => current && setFile(read),
      (reason) => current && setError(describeError(reason)),
    );
    return () => {
      current = false;
    };
  }, [cwd, path, changes, isEdited]);
  const lines = useMemo(() => (file?.text ? highlightLines(file.text.replace(/\r\n/g, "\n"), languageOf(path)) : []), [file, path]);
  const line = useStore((state) => state.openLine);
  const source = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (line) source.current?.querySelector(".at-line")?.scrollIntoView({ block: "center" });
  }, [line, lines]);
  const save = () =>
    attempt(async () => {
      if (!file || edited === null) return;
      const version = await call("workspace/write", { cwd, path, text: edited, version: file.version });
      setFile({ ...file, text: edited, version });
      setEdited(null);
      void refreshChanges(cwd);
    });
  return (
    <>
      <PaneHeader onClose={close}>
        <button type="button" onClick={onBack} disabled={edited !== null}>
          All files
        </button>
        <span className="path" title={path} data-file={path}>
          <bdi>{path}</bdi>
        </span>
        <span className="space" />
        {edited !== null ? (
          <>
            <button type="button" onClick={() => setEdited(null)}>
              Cancel
            </button>
            <button type="button" className="primary" title="Ctrl+S" onClick={() => void save()}>
              Save
            </button>
          </>
        ) : (
          !isPhone && (
            <>
              {file?.text != null && (
                <button type="button" onClick={() => setEdited(file.text!.replace(/\r\n/g, "\n"))}>
                  Edit
                </button>
              )}
              {file && <EditorButton path={path} line={line ?? undefined} />}
            </>
          )
        )}
      </PaneHeader>
      {error ? (
        <Empty title="This file cannot be shown">{error}</Empty>
      ) : edited !== null ? (
        <textarea
          className="editor"
          aria-label={`Text of ${path}`}
          autoFocus
          spellCheck={false}
          value={edited}
          onChange={(event) => setEdited(event.target.value)}
          onKeyDown={(event) => {
            if ((event.ctrlKey || event.metaKey) && event.key === "s") {
              event.preventDefault();
              void save();
            }
          }}
        />
      ) : file?.image ? (
        <div className="picture">
          <img src={file.image} alt={path} />
        </div>
      ) : file?.text != null ? (
        <div className="pane-body source" ref={source}>
          <table>
            <tbody>
              {lines.map((html, index) => (
                <tr key={index} className={index + 1 === line ? "at-line" : undefined} data-file={path} data-line={index + 1}>
                  <td className="number">{index + 1}</td>
                  <td className="line" dangerouslySetInnerHTML={{ __html: html || " " }} />
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : (
        file && <Empty title="This file cannot be shown">It is not text, or it is larger than 2 MB.</Empty>
      )}
    </>
  );
}
