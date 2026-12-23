import { ArrowLeft, Ellipsis, ExternalLink, FileText, FolderKanban, FolderOpen, Image, MessageSquarePlus, Plus, Trash2, X } from "lucide-react";
import { type DragEvent, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { Effort, FileContent, FileData, Mode, Project, ProjectFile, SessionInfo } from "../api";
import { isPhone } from "../platform";
import { canOpen, fileSize, isMarkdown, looseSessions } from "../projects";
import { loadSettings, useValues } from "../settingsStore";
import { addProjectFiles, changeProject, closeProjects, deleteProject, deleteProjectFile, makeProject, moveSessions, openProjects } from "../projectStore";
import {
  attempt,
  call,
  chooseProject,
  describeError,
  mentionFile,
  NEW,
  openSession,
  sessionTitle,
  toast,
  useStore,
} from "../store";
import { EFFORTS, MAX_FILE, MODES, readData } from "./Composer";
import { highlightLines, languageOf } from "./highlight";
import { Markdown } from "./Markdown";
import { age, folderName, IconButton, Menu } from "./parts";
import { Confirm, effortOptions, ModelSelect, Row, Section, Select, Toggle } from "./settings/fields";

const SHOWN_SESSIONS = 8;

/** Everything about the user's projects, in place of the conversation. */
export function Projects({ page }: { page: string }) {
  const project = useStore((state) => state.projectList[page]);
  const connected = useStore((state) => state.connection === "ready");
  // The models to choose from.
  useEffect(() => {
    if (connected && !isPhone) void loadSettings();
  }, [connected]);
  return (
    <div className="settings projects">
      <div className="settings-page">
        {project ? <ProjectPage key={project.id} project={project} /> : page === "new" ? <NewProject /> : <AllProjects />}
      </div>
    </div>
  );
}

function Header({ children, back }: { children: ReactNode; back?: boolean }) {
  return (
    <header>
      {back && (
        <IconButton label="All projects" onClick={() => openProjects()}>
          <ArrowLeft size={18} />
        </IconButton>
      )}
      {children}
      <IconButton label="Close the projects" keys="Esc" onClick={closeProjects}>
        <X size={18} />
      </IconButton>
    </header>
  );
}

function AllProjects() {
  const projects = useStore((state) => state.projectList);
  const sessions = useStore((state) => state.sessions);
  const own = (project: Project) => Object.values(sessions).filter((session) => session.project === project.id && !session.archived);
  const latest = (project: Project) => Math.max(project.created_ms, ...own(project).map((session) => session.updated_ms));
  const sorted = Object.values(projects).sort((a, b) => latest(b) - latest(a));
  return (
    <>
      <Header>
        <h2>Projects</h2>
        {!isPhone && (
          <button type="button" className="primary" onClick={() => openProjects("new")}>
            <Plus size={15} /> New project
          </button>
        )}
      </Header>
      {sorted.length === 0 ? (
        <div className="projects-empty">
          <p>
            A project is a folder with its own instructions and files. Each session in it knows them, and what Pony makes there, such as plans and reports, is kept for the next sessions.
          </p>
          <p>{isPhone ? "You can make one on your computer." : "The sessions that you have stay where they are until you move them into a project."}</p>
        </div>
      ) : (
        <ul className="project-cards">
          {sorted.map((project) => (
            <li key={project.id}>
              <button type="button" onClick={() => openProjects(project.id)}>
                <strong>
                  <FolderKanban size={17} /> <span className="cut">{project.name}</span>
                </strong>
                <span className="project-about">{project.instructions?.split("\n")[0] || project.cwd}</span>
                <small>
                  {count(own(project).length, "session")}, {count(project.files.length, "file")} · {age(latest(project))}
                </small>
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

const count = (number: number, what: string) => `${number} ${what}${number === 1 ? "" : "s"}`;

/** The folders that the user has worked in, the latest first. */
function useFolders(first: string): string[] {
  const sessions = useStore((state) => state.sessions);
  const latest = Object.values(sessions).sort((a, b) => b.updated_ms - a.updated_ms);
  return [...new Set([first, ...latest.map(({ cwd }) => cwd)])].filter(Boolean);
}

function FolderChoice({ id, value, onChange }: { id: string; value: string; onChange: (cwd: string) => void }) {
  const folders = useFolders(value);
  const pick = async () => {
    const picked = await attempt(() => call("app/pick_folder", {}));
    if (picked) onChange(picked);
  };
  return (
    <>
      {folders.length > 0 && <Select id={id} value={value} options={folders.map((folder) => [folder, folderName(folder)])} onChange={onChange} />}
      <button type="button" id={folders.length > 0 ? undefined : id} onClick={() => void pick()}>
        <FolderOpen size={15} /> {folders.length > 0 ? "Another" : "Choose a folder"}
      </button>
    </>
  );
}

function NewProject() {
  const { newProjectFolder, folder, sessions, projectList } = useStore();
  const [cwd, setCwd] = useState(newProjectFolder ?? folder ?? "");
  const [name, setName] = useState("");
  const [instructions, setInstructions] = useState("");
  const [bring, setBring] = useState(true);
  const [busy, setBusy] = useState(false);
  const loose = looseSessions(Object.values(sessions), cwd, projectList);
  const save = async () => {
    setBusy(true);
    const made = await makeProject({ name: name.trim() || folderName(cwd), cwd, instructions }, bring ? loose.map((session) => session.session_id) : []);
    if (!made) setBusy(false);
  };
  return (
    <>
      <Header back>
        <h2>New project</h2>
      </Header>
      <section>
        <Row label="Folder" hint={cwd || "Sessions of the project work here."}>
          {(id) => <FolderChoice id={id} value={cwd} onChange={setCwd} />}
        </Row>
        <Row label="Name">{(id) => <input id={id} autoFocus maxLength={80} value={name} placeholder={cwd ? folderName(cwd) : "What you work on"} onChange={(event) => setName(event.target.value)} />}</Row>
        <Row label="Instructions" hint="Each new session of the project starts with them. You can change them later." wide>
          {(id) => <textarea id={id} rows={6} value={instructions} placeholder={PLACEHOLDER} onChange={(event) => setInstructions(event.target.value)} />}
        </Row>
        {loose.length > 0 && (
          <Row label={`Bring in the ${count(loose.length, "session")} of this folder`} hint="Otherwise they stay in the list under the name of the folder. You can move each one later.">
            {(id) => <Toggle id={id} value={bring} onChange={setBring} />}
          </Row>
        )}
        <div className="form-buttons">
          <button type="button" className="primary" disabled={!cwd || busy} onClick={() => void save()}>
            Make the project
          </button>
          <button type="button" onClick={() => openProjects()}>
            Cancel
          </button>
        </div>
      </section>
    </>
  );
}

const PLACEHOLDER = "What this is about, who it is for, and what Pony should always keep in mind.";

function ProjectPage({ project }: { project: Project }) {
  const { id, name, cwd, files } = project;
  const shown = useStore((state) => files.find((file) => file.path === state.projectFile));
  const start = () => {
    openSession(null);
    chooseProject(id);
  };
  return (
    <>
      <Header back>
        <div className="project-name">
          <h2 className="cut">{name}</h2>
          <p className="cut" title={cwd}>
            {cwd}
          </p>
        </div>
        <button type="button" className="primary" onClick={start}>
          <Plus size={15} /> New session
        </button>
        {!isPhone && (
          <Menu
            end
            label="More for this project"
            className="icon"
            button={<Ellipsis size={17} />}
            items={[
              { label: "Show the working folder", icon: <FolderOpen size={15} />, onPick: () => void attempt(() => call("app/reveal", { cwd, path: "" })) },
              { label: "Show the folder with its files", icon: <FolderOpen size={15} />, onPick: () => void attempt(() => call("app/reveal", { cwd: project.folder, path: "" })) },
              "line",
              { label: "Delete the project", icon: <Trash2 size={15} />, danger: true, onPick: () => useStore.setState({ deleting: id }) },
            ]}
          />
        )}
      </Header>
      <div className="project-columns">
        <div>
          <Section title="Made by Pony" hint="Plans, reports and other results that sessions of this project saved.">
            <FileList project={project} files={files.filter((file) => file.by_pony)} none="Nothing yet. Ask Pony to save something for the project, such as a plan." />
          </Section>
          <AddedFiles project={project} />
          <SessionList project={project} />
        </div>
        <div>
          <Instructions project={project} />
          {!isPhone && <Defaults project={project} />}
        </div>
      </div>
      {shown && <FileDialog key={shown.path} project={project} file={shown} />}
    </>
  );
}

function Instructions({ project: { id, instructions = "" } }: { project: Project }) {
  const [text, setText] = useState(instructions);
  if (isPhone)
    return instructions ? (
      <Section title="Instructions">
        <p className="project-instructions">{instructions}</p>
      </Section>
    ) : null;
  const changed = text.trim() !== instructions.trim();
  return (
    <Section title="Instructions" hint="Each new session starts with them. Sessions that have begun keep the ones from their start.">
      <textarea aria-label="Instructions" rows={9} value={text} placeholder={PLACEHOLDER} onChange={(event) => setText(event.target.value)} />
      {changed && (
        <div className="form-buttons">
          <button type="button" className="primary" onClick={() => void changeProject(id, { instructions: text })}>
            Save
          </button>
          <button type="button" onClick={() => setText(instructions)}>
            Cancel
          </button>
        </div>
      )}
    </Section>
  );
}

const isEffort = (value: unknown): value is Effort => typeof value === "string" && value in EFFORTS;

/** How new sessions of the project start. Each change counts at once. */
function Defaults({ project }: { project: Project }) {
  const { id, name, cwd, model, effort, mode, copy } = project;
  const [title, setTitle] = useState(name);
  const main = useValues();
  const put = (change: Parameters<typeof changeProject>[1]) => void changeProject(id, change);
  const rename = () => {
    if (title.trim() && title.trim() !== name) put({ name: title });
    else setTitle(name);
  };
  return (
    <Section title="Settings" hint="They count for new sessions. You can still choose something else for a single one.">
      <Row label="Name">
        {(field) => <input id={field} maxLength={80} value={title} onChange={(event) => setTitle(event.target.value)} onBlur={rename} onKeyDown={(event) => event.key === "Enter" && event.currentTarget.blur()} />}
      </Row>
      <Row label="Folder">{(field) => <FolderChoice id={field} value={cwd} onChange={(cwd) => put({ cwd })} />}</Row>
      <Row label="Model">{(field) => <ModelSelect id={field} value={model ?? ""} normal={main.model ? `Default, ${main.model}` : "Default"} onChange={(model) => put({ model: model || null })} />}</Row>
      <Row label="Effort">{(field) => <Select id={field} value={effort ?? ""} options={effortOptions(isEffort(main.effort) ? `Default, ${EFFORTS[main.effort]}` : "Default")} onChange={(effort) => put({ effort: (effort || null) as Effort | null })} />}</Row>
      <Row label="Permission mode" hint={mode ? MODES[mode][1] : undefined}>
        {(field) => (
          <Select id={field} value={mode ?? ""} options={[["", "The last one you used"], ...Object.entries(MODES).map(([value, [name]]): [string, string] => [value, name])]} onChange={(mode) => put({ mode: (mode || null) as Mode | null })} />
        )}
      </Row>
      <Row label="Own copy of the folder" hint="Nothing changes in the folder until you bring the work in.">
        {(field) => <Toggle id={field} value={!!copy} onChange={(copy) => put({ copy })} />}
      </Row>
    </Section>
  );
}

function AddedFiles({ project }: { project: Project }) {
  const picker = useRef<HTMLInputElement>(null);
  const [over, setOver] = useState(false);
  const [busy, setBusy] = useState(false);
  const add = async (list: Iterable<File>) => {
    setBusy(true);
    const files: FileData[] = [];
    for (const file of list) {
      if (file.size > MAX_FILE) toast(`${file.name} is larger than ${MAX_FILE / 1024 / 1024} MB.`, true);
      else {
        const data = await readData(file).catch(() => null);
        if (data === null) toast(`${file.name} cannot be read. A folder cannot be added.`, true);
        else files.push({ name: file.name, data });
      }
    }
    await addProjectFiles(project.id, files);
    setBusy(false);
  };
  const drop = (event: DragEvent) => {
    event.preventDefault();
    setOver(false);
    void add([...event.dataTransfer.files]);
  };
  const list = <FileList project={project} files={project.files.filter((file) => !file.by_pony)} none={isPhone ? "None yet." : "Drop files here, such as a brief, notes or a picture of the design."} />;
  if (isPhone) return <Section title="Your files">{list}</Section>;
  return (
    <div
      className={`drop ${over ? "over" : ""}`}
      onDragOver={(event) => {
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={drop}
    >
      <Section title="Your files" hint="All sessions of the project can read them. They are copies, so the originals stay as they are.">
        {list}
        <button type="button" disabled={busy} onClick={() => picker.current?.click()}>
          <Plus size={15} /> {busy ? "Adding…" : "Add files"}
        </button>
        <input
          ref={picker}
          type="file"
          multiple
          hidden
          aria-label="Files to add"
          onChange={({ target }) => {
            void add([...(target.files ?? [])]);
            target.value = "";
          }}
        />
      </Section>
    </div>
  );
}

export function FileIcon({ name }: { name: string }) {
  return /\.(png|jpe?g|gif|webp|svg)$/i.test(name) ? <Image size={16} /> : <FileText size={16} />;
}

function FileList({ project, files, none }: { project: Project; files: ProjectFile[]; none: string }) {
  if (files.length === 0) return <p className="nothing">{none}</p>;
  return (
    <ul className="project-files">
      {files.map(({ path, name, bytes, changed_ms }) => (
        <li key={path}>
          <button type="button" onClick={() => openProjects(project.id, path)}>
            <FileIcon name={name} />
            <span className="cut">{name}</span>
            <small>
              {fileSize(bytes)} · {age(changed_ms)}
            </small>
          </button>
        </li>
      ))}
    </ul>
  );
}

function SessionList({ project }: { project: Project }) {
  const sessions = useStore((state) => state.sessions);
  const projects = useStore((state) => state.projectList);
  const [all, setAll] = useState(false);
  const latest = (list: SessionInfo[]) => list.toSorted((a, b) => b.updated_ms - a.updated_ms);
  const own = latest(Object.values(sessions).filter((session) => session.project === project.id && !session.archived));
  const loose = looseSessions(Object.values(sessions), project.cwd, projects).filter((session) => !session.archived);
  return (
    <Section title="Sessions">
      {own.length === 0 && <p className="nothing">None yet.</p>}
      <ul className="project-files">
        {own.slice(0, all ? undefined : SHOWN_SESSIONS).map((session) => (
          <li key={session.session_id}>
            <button type="button" onClick={() => openSession(session.session_id)}>
              <span className={`dot ${session.state}`} />
              <span className="cut">{sessionTitle(session)}</span>
              <small>{session.state === "needs_you" ? "Needs you" : age(session.updated_ms)}</small>
            </button>
          </li>
        ))}
      </ul>
      <div className="form-buttons">
        {!all && own.length > SHOWN_SESSIONS && (
          <button type="button" onClick={() => setAll(true)}>
            Show all {own.length}
          </button>
        )}
        {!isPhone && loose.length > 0 && (
          <button type="button" onClick={() => void moveSessions(loose.map((session) => session.session_id), project.id)}>
            Bring in {count(loose.length, "other session")} of this folder
          </button>
        )}
      </div>
    </Section>
  );
}

/** Opens as soon as it is drawn, and closes with Escape or a click beside it. */
function Dialog({ label, className = "", onClose, children }: { label: string; className?: string; onClose: () => void; children: (close: () => void) => ReactNode }) {
  const dialog = useRef<HTMLDialogElement>(null);
  useEffect(() => dialog.current?.showModal(), []);
  const close = () => dialog.current?.close();
  return (
    <dialog ref={dialog} className={`keys ${className}`} aria-label={label} onClose={onClose} onClick={(event) => event.target === dialog.current && close()}>
      {children(close)}
    </dialog>
  );
}

function FileDialog({ project, file: { path, name } }: { project: Project; file: ProjectFile }) {
  const [file, setFile] = useState<FileContent>();
  const [problem, setProblem] = useState("");
  const cwd = project.folder;
  useEffect(() => {
    call("workspace/read", { cwd, path }).then(setFile, (error) => setProblem(describeError(error)));
  }, [cwd, path]);
  const lines = useMemo(() => (file?.text && !isMarkdown(name) ? highlightLines(file.text.replace(/\r\n/g, "\n"), languageOf(name)) : []), [file, name]);
  const use = () => {
    openSession(null);
    chooseProject(project.id);
    mentionFile(NEW, name);
  };
  return (
    <Dialog label={name} className="file-dialog" onClose={() => useStore.setState({ projectFile: null })}>
      {(close) => (
        <>
          <header>
            <h2 className="cut">{name}</h2>
            <IconButton label="Close" onClick={close}>
              <X size={16} />
            </IconButton>
          </header>
          <div className="file-dialog-body">
            {problem ? (
              <p className="nothing">{problem}</p>
            ) : file?.image ? (
              <img src={file.image} alt={name} />
            ) : file?.text != null ? (
              isMarkdown(name) ? (
                <Markdown text={file.text} />
              ) : (
                <pre dangerouslySetInnerHTML={{ __html: lines.join("\n") }} />
              )
            ) : (
              file && <p className="nothing">There is no preview for this file.</p>
            )}
          </div>
          <footer className="form-buttons">
            <button type="button" className="primary" onClick={use}>
              <MessageSquarePlus size={15} /> Use in a new session
            </button>
            {!isPhone && (
              <>
                {canOpen(name) && (
                  <button type="button" onClick={() => void attempt(() => call("app/open_file", { cwd, path }))}>
                    <ExternalLink size={15} /> Open
                  </button>
                )}
                <button type="button" onClick={() => void attempt(() => call("app/reveal", { cwd, path }))}>
                  <FolderOpen size={15} /> Show in its folder
                </button>
                <span className="space" />
                <Confirm className="quiet" question="Delete it for good?" yes="Delete" onConfirm={() => void deleteProjectFile(project.id, path)}>
                  <Trash2 size={15} /> Delete
                </Confirm>
              </>
            )}
          </footer>
        </>
      )}
    </Dialog>
  );
}

/** Asks before a project is deleted. */
export function DeleteDialog() {
  const project = useStore((state) => (state.deleting ? state.projectList[state.deleting] : undefined));
  return project && <Delete key={project.id} project={project} />;
}

/** Says exactly what goes and what stays. */
function Delete({ project: { id, name, cwd, files } }: { project: Project }) {
  const sessions = useStore((state) => state.sessions);
  const own = Object.values(sessions).filter((session) => session.project === id).length;
  const [tasks, setTasks] = useState(0);
  const [archived, setArchived] = useState(false);
  useEffect(() => {
    call("schedule/list", {}).then(
      (tasks) => setTasks(tasks.filter(({ task, enabled }) => enabled && task.project === id).length),
      () => {},
    );
  }, [id]);
  return (
    <Dialog label={`Delete ${name}`} className="delete-dialog" onClose={() => useStore.setState({ deleting: null })}>
      {(close) => (
        <>
          <header>
            <h2>Delete {name}?</h2>
            <IconButton label="Close" onClick={close}>
              <X size={16} />
            </IconButton>
          </header>
          <ul>
            <li>
              The working folder <strong title={cwd}>{folderName(cwd)}</strong> stays exactly as it is.
            </li>
            <li>
              The instructions{files.length > 0 && ` and ${files.length === 1 ? "the file" : `all ${files.length} files`} in the project, yours and Pony's,`} are deleted for good.
            </li>
            {own > 0 && <li>{own === 1 ? "Its session stays" : `Its ${own} sessions stay`} in the list, under the name of the folder.</li>}
            {tasks > 0 && <li>{tasks === 1 ? "Its scheduled task is" : `Its ${tasks} scheduled tasks are`} paused.</li>}
          </ul>
          {own > 0 && (
            <Row label="Also archive the sessions" hint="You find them again with “Show archived sessions”.">
              {(field) => <Toggle id={field} value={archived} onChange={setArchived} />}
            </Row>
          )}
          <footer className="form-buttons">
            <button
              type="button"
              className="danger"
              onClick={() => {
                close();
                void deleteProject(id, archived);
              }}
            >
              Delete the project
            </button>
            <button type="button" autoFocus onClick={close}>
              Cancel
            </button>
          </footer>
        </>
      )}
    </Dialog>
  );
}

/** Asks which project some sessions should go to. */
export function MoveDialog() {
  const moving = useStore((state) => state.moving);
  return moving && <Move key={moving.join()} ids={moving} />;
}

function Move({ ids }: { ids: string[] }) {
  const projects = useStore((state) => state.projectList);
  const first = useStore((state) => state.sessions[ids[0]!]);
  const now = first?.project && projects[first.project] ? first.project : null;
  return (
    <Dialog label="Move to a project" onClose={() => useStore.setState({ moving: null })}>
      {(close) => {
        const go = (project: string | null) => {
          close();
          if (project !== now) void moveSessions(ids, project);
        };
        return (
          <>
            <header>
              <h2>Move to a project</h2>
              <IconButton label="Close" onClick={close}>
                <X size={16} />
              </IconButton>
            </header>
            <p className="move-hint">With its next message, the session gets the project's instructions and files. It still works in the folder {first && folderName(first.cwd)}.</p>
            <div className="move-list">
              {Object.values(projects).map(({ id, name, cwd }) => (
                <button type="button" key={id} aria-pressed={id === now} onClick={() => go(id)}>
                  <FolderKanban size={16} /> <span className="cut">{name}</span> <small className="cut">{folderName(cwd)}</small>
                </button>
              ))}
              {now && (
                <button type="button" onClick={() => go(null)}>
                  <X size={16} /> Take it out of its project
                </button>
              )}
              <button
                type="button"
                onClick={() => {
                  close();
                  openProjects("new", null, first?.cwd);
                }}
              >
                <Plus size={16} /> New project
              </button>
            </div>
          </>
        );
      }}
    </Dialog>
  );
}
