import { FolderOpen, Pencil, Play, Plus, Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import type { Mode, ScheduledTask, SessionInfo, TaskRun, TaskText, When } from "../../api";
import { DAYS, dayOf, describeWhen, type Kind, kindOf, moment, split, type Unit, UNITS, WEEKDAYS } from "../../schedule";
import { useValues } from "../../settingsStore";
import { attempt, call, describeError, openSession, startWithComputer, useOwnProject, useProject, useStore } from "../../store";
import { MODES } from "../Composer";
import { folderName, IconButton } from "../parts";
import { Confirm, type Found, ModelSelect, Result, Row, Section, Select, Toggle } from "./fields";

const SHOWN_RUNS = 5;

/** Tasks that start a session at set times. */
export function SchedulePage() {
  const [tasks, setTasks] = useState<ScheduledTask[]>();
  const [problem, setProblem] = useState("");
  // The open one, or `null` for a new one.
  const [open, setOpen] = useState<ScheduledTask | null>();
  const look = useCallback(
    () =>
      call("schedule/list", {}).then(
        (tasks) => {
          setTasks(tasks);
          setProblem("");
        },
        (error) => setProblem(describeError(error)),
      ),
    [],
  );
  useEffect(() => {
    void look();
    const timer = setInterval(look, 3000);
    return () => clearInterval(timer);
  }, [look]);
  const change = async (work: () => Promise<ScheduledTask[]>) => {
    const next = await attempt(work);
    if (next) setTasks(next);
    void startWithComputer();
  };
  if (open !== undefined) {
    return (
      <TaskForm
        key={open?.id}
        before={open?.task}
        onClose={() => setOpen(undefined)}
        onSave={async (task) => {
          setTasks(await call("schedule/save", { id: open?.id, task }));
          void startWithComputer();
        }}
      />
    );
  }
  return (
    <Section title="Your scheduled tasks" hint="Each one starts a new session at set times, also while this window is closed. The computer has to be on and awake. What was missed runs once as soon as Pony is back.">
      {problem && <p className="result bad">{problem}</p>}
      <ul className="cards">
        {tasks?.map((task) => (
          <TaskCard key={task.id} task={task} onEdit={() => setOpen(task)} change={change} />
        ))}
      </ul>
      {tasks?.length === 0 && <p className="nothing">There are none yet.</p>}
      {!problem && (
        <button type="button" onClick={() => setOpen(null)}>
          <Plus size={15} /> Add a task
        </button>
      )}
    </Section>
  );
}

function TaskCard({ task: { id, task, enabled, next_ms, waits, runs }, onEdit, change }: { task: ScheduledTask; onEdit: () => void; change: (work: () => Promise<ScheduledTask[]>) => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const project = useStore((state) => (task.project ? state.projectList[task.project] : undefined));
  const isOver = !enabled && task.when.type === "once" && runs.length > 0;
  const state = waits ? `Waits: ${waits}` : enabled ? (next_ms ? `Next ${moment(next_ms)}` : "Starts now") : isOver ? "Is over" : "Paused";
  const run = async () => {
    setBusy(true);
    await change(() => call("schedule/run", { id }));
    setBusy(false);
  };
  return (
    <li className={`card ${enabled || waits ? "" : "off"}`}>
      <div className="card-text">
        <strong>{task.name}</strong>
        <p>
          {describeWhen(task.when)}, in <span title={task.cwd}>{project?.name ?? folderName(task.cwd)}</span>
        </p>
        <p className={waits ? "task-waits" : ""}>{state}</p>
        {runs.length > 0 && (
          <ul className="task-runs" aria-label={`Runs of ${task.name}`}>
            {runs.slice(0, SHOWN_RUNS).map((run) => (
              <Run key={`${run.at_ms} ${run.session_id}`} run={run} />
            ))}
          </ul>
        )}
        <div className="card-buttons">
          <button type="button" disabled={busy} onClick={() => void run()}>
            <Play size={13} /> {busy ? "Starting…" : "Run now"}
          </button>
        </div>
      </div>
      {!isOver && <Toggle label={`Run ${task.name}`} value={enabled} onChange={(enabled) => void change(() => call("schedule/enable", { id, enabled }))} />}
      <IconButton label={`Change ${task.name}`} onClick={onEdit}>
        <Pencil size={15} />
      </IconButton>
      <Confirm className="icon" question="Remove this task? Its sessions stay." yes="Remove" onConfirm={() => void change(() => call("schedule/delete", { id }))}>
        <Trash2 size={15} aria-label={`Remove ${task.name}`} />
      </Confirm>
    </li>
  );
}

const STATES: Record<SessionInfo["state"], string> = { idle: "Done", working: "Working", needs_you: "Needs you" };

function Run({ run: { at_ms, session_id, problem } }: { run: TaskRun }) {
  const session = useStore((state) => (session_id ? state.sessions[session_id] : undefined));
  return (
    <li>
      {session ? (
        <button type="button" className="link" onClick={() => openSession(session.session_id)}>
          {moment(at_ms)}
        </button>
      ) : (
        <span>{moment(at_ms)}</span>
      )}
      <span className={problem ? "wrong" : ""}>{problem ? `Did not start: ${problem}` : session ? STATES[session.state] : "Its session is gone"}</span>
    </li>
  );
}

function TaskForm({ before, onSave, onClose }: { before?: TaskText; onSave: (task: TaskText) => Promise<void>; onClose: () => void }) {
  const known = useStore((state) => state.sessions);
  const shown = useProject();
  const shownProject = useOwnProject();
  const projects = useStore((state) => state.projectList);
  const newMode = useStore((state) => state.mode);
  const values = useValues();
  const hasLocal = Object.values<{ server?: unknown }>(values.models ?? {}).some(({ server }) => server);
  const when = before?.when;
  const [count, unitBefore] = split(when?.type === "every" ? when.minutes : 120);
  const [prompt, setPrompt] = useState(before?.prompt ?? "");
  const [name, setName] = useState(before?.name ?? "");
  const [cwd, setCwd] = useState(before?.cwd ?? shown ?? "");
  const [project, setProject] = useState((before ? before.project : shownProject?.id) ?? "");
  // Both are in one list: a project has a folder of its own.
  const own = projects[project];
  const setPlace = (place: string) => {
    const picked = projects[place];
    setProject(picked ? place : "");
    setCwd(picked?.cwd ?? place);
  };
  const [kind, setKind] = useState<Kind>(when ? kindOf(when) : "daily");
  const [time, setTime] = useState(when?.type === "daily" ? when.time : "09:00");
  const [days, setDays] = useState(when?.type === "daily" && when.days?.length ? when.days : WEEKDAYS);
  const [at, setAt] = useState(when?.type === "once" ? when.at : `${dayOf(new Date(Date.now() + 86_400_000))}T09:00`);
  const [every, setEvery] = useState(String(count));
  const [unit, setUnit] = useState<Unit>(unitBefore);
  const [model, setModel] = useState(before?.model ?? "");
  const [mode, setMode] = useState<Mode>(before?.mode ?? newMode);
  const [copy, setCopy] = useState(before?.copy ?? false);
  const [startModel, setStartModel] = useState(before?.start_model ?? false);
  const [found, setFound] = useState<Found>(null);
  const [busy, setBusy] = useState(false);

  const firstLine = prompt.trim().split("\n")[0]!;
  const ownName = firstLine.length > 50 ? `${firstLine.slice(0, 49)}…` : firstLine;
  const folders = [...new Set([cwd, ...Object.values(known).map((session) => session.cwd)])].filter(Boolean);
  const readWhen = (): When => {
    if (kind === "once") {
      if (!at) throw new Error("Choose a day and a time.");
      return { type: "once", at: at.slice(0, 16) };
    }
    if (kind === "every") {
      if (!/^[1-9]\d{0,5}$/.test(every.trim())) throw new Error("Write how often as a whole number.");
      return { type: "every", minutes: Number(every) * UNITS[unit] };
    }
    if (!time) throw new Error("Choose a time.");
    if (kind === "days" && days.length === 0) throw new Error("Choose at least one day.");
    return { type: "daily", time: time.slice(0, 5), days: kind === "daily" ? [] : kind === "weekdays" ? WEEKDAYS : days };
  };
  const save = async () => {
    setBusy(true);
    setFound(null);
    try {
      if (!prompt.trim()) throw new Error("Write what Pony should do.");
      if (!cwd) throw new Error("Choose a project folder.");
      await onSave({ name: name.trim() || ownName, prompt: prompt.trim(), cwd: own?.cwd ?? cwd, project: own?.id ?? null, when: readWhen(), model: model || null, effort: before?.effort ?? null, mode, copy, start_model: startModel });
      onClose();
    } catch (error) {
      setFound({ text: describeError(error), bad: true });
      setBusy(false);
    }
  };
  const pick = async () => {
    const picked = await attempt(() => call("app/pick_folder", {}));
    if (picked) setPlace(picked);
  };
  return (
    <Section title={before ? "Change a task" : "New task"}>
      <Row label="What to do" hint="Each session starts with this message." wide>
        {(id) => <textarea id={id} rows={4} autoFocus={!before} value={prompt} placeholder="Look for packages with a newer version, and say which updates are safe." onChange={(event) => setPrompt(event.target.value)} />}
      </Row>
      <Row label="Name">{(id) => <input id={id} value={name} placeholder={ownName || "The start of the text"} onChange={(event) => setName(event.target.value)} />}</Row>
      <Row label="Project or folder" hint={own?.cwd ?? cwd}>
        {(id) => (
          <>
            <Select
              id={id}
              value={own?.id ?? cwd}
              options={[...Object.values(projects).map(({ id, name }): [string, string] => [id, `${name} (project)`]), ...folders.map((folder): [string, string] => [folder, folderName(folder)])]}
              onChange={setPlace}
            />
            <IconButton label="Choose another folder" onClick={() => void pick()}>
              <FolderOpen size={16} />
            </IconButton>
          </>
        )}
      </Row>
      <Row label="When">
        {(id) => (
          <Select
            id={id}
            value={kind}
            onChange={(kind) => setKind(kind as Kind)}
            options={[["daily", "Every day"], ["weekdays", "On weekdays"], ["days", "On certain days"], ["every", "Every so often"], ["once", "Once"]]}
          />
        )}
      </Row>
      {kind === "days" && (
        <Row label="Days">
          {(id) => (
            <div id={id} className="task-days" role="group" aria-label="Days">
              {DAYS.map(([day, name]) => (
                <button type="button" key={day} aria-pressed={days.includes(day)} onClick={() => setDays(days.includes(day) ? days.filter((one) => one !== day) : [...days, day])}>
                  {name}
                </button>
              ))}
            </div>
          )}
        </Row>
      )}
      {kind === "every" ? (
        <Row label="How often">
          {(id) => (
            <>
              <input id={id} className="number task-count" inputMode="numeric" value={every} onChange={(event) => setEvery(event.target.value)} />
              <Select label="Unit" value={unit} onChange={(unit) => setUnit(unit as Unit)} options={Object.keys(UNITS).map((unit) => [unit, unit])} />
            </>
          )}
        </Row>
      ) : kind === "once" ? (
        <Row label="Day and time">{(id) => <input id={id} type="datetime-local" value={at} onChange={(event) => setAt(event.target.value)} />}</Row>
      ) : (
        <Row label="Time">{(id) => <input id={id} type="time" value={time} onChange={(event) => setTime(event.target.value)} />}</Row>
      )}
      <Row label="Model">{(id) => <ModelSelect id={id} value={model} normal="The one of the project" onChange={setModel} />}</Row>
      {hasLocal && (
        <Row label="Start the model if it is off" hint="For models on this computer. If this is off, the task waits until you start the model yourself, so it never takes the graphics card while you use it for something else.">
          {(id) => <Toggle id={id} value={startModel} onChange={setStartModel} />}
        </Row>
      )}
      <Row label="Permission mode" hint={`${MODES[mode][1]}. If Pony has to ask, the session waits for you.`}>
        {(id) => <Select id={id} value={mode} onChange={(mode) => setMode(mode as Mode)} options={Object.entries(MODES).map(([value, [name]]) => [value, name])} />}
      </Row>
      <Row label="Own copy of the project" hint="Nothing changes in the project until you bring the work in.">
        {(id) => <Toggle id={id} value={copy} onChange={setCopy} />}
      </Row>
      <Result found={found} />
      <div className="form-buttons">
        <button type="button" className="primary" disabled={busy} onClick={() => void save()}>
          Save
        </button>
        <button type="button" onClick={onClose}>
          Cancel
        </button>
      </div>
    </Section>
  );
}
