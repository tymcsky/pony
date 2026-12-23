import { ArrowUp, ChevronDown, Copy, FileText, Folder, FolderKanban, Paperclip, Plus, Settings2, Slash, Square, X } from "lucide-react";
import { type ClipboardEvent, type DragEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Effort, Mode } from "../api";
import { isPhone } from "../platform";
import { matching } from "../projects";
import type { SessionView } from "../session";
import { openProjects } from "../projectStore";
import {
  call,
  chooseFolder,
  chooseProject,
  configure,
  emptyDraft,
  mentionFile,
  NEW,
  newDefaults,
  openSettings,
  pickFolder,
  trust,
  send,
  sendMessage,
  setDraft,
  setMode,
  setOwnCopy,
  slashCommands,
  toast,
  useFolder,
  useOwnProject,
  useProject,
  useStore,
} from "../store";
import { LocalBar } from "./LocalBar";
import { folderName, IconButton, Menu, type MenuItem, Meter, shortNumber } from "./parts";

export const MODES: Record<Mode, [string, string]> = {
  ask: ["Ask", "Asks about each change and each command"],
  accept_edits: ["Accept edits", "Changes project files, and asks about commands that could do more"],
  plan: ["Plan", "Changes nothing until you approve a plan"],
  auto: ["Auto", "Changes project files, checks other calls itself, and only asks about unusual ones"],
};
export const EFFORTS: Record<Effort, string> = {
  low: "Low",
  medium: "Medium",
  high: "High",
  xhigh: "Very high",
  max: "Maximum",
};
const IMAGES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const MAX_IMAGE = 10 * 1024 * 1024;
export const MAX_FILE = 20 * 1024 * 1024;
/** All files of a message have to fit into one request to the background process. */
const MAX_ALL = 40 * 1024 * 1024;

interface Suggestion {
  label: string;
  description?: string;
  pick: () => void;
}

export function Composer({ view }: { view?: SessionView }) {
  const active = useStore((state) => state.active);
  const key = active ?? NEW;
  const draft = useStore((state) => state.drafts[key]) ?? emptyDraft;
  const folder = useFolder();
  const projectFolder = useProject();
  const project = useStore((state) => (projectFolder ? state.projects[projectFolder] : undefined));
  const own = useOwnProject();
  const connected = useStore((state) => state.connection === "ready");
  const field = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const [suggestions, setSuggestions] = useState<Suggestion[]>([]);
  const [chosen, setChosen] = useState(0);
  const [sending, setSending] = useState(false);
  const { text, images, files } = draft;
  const attached = images.length + files.length;
  const working = !!view?.workingSince;
  // What Pony suggests to write, as long as nothing else is there.
  const next = !working && !text && attached === 0 && !view?.queued.length && !view?.approvals.length ? view?.next : null;
  const takeNext = () => {
    if (next) setDraft(key, { text: next });
    field.current?.focus();
  };
  // What the user wrote before, the latest first.
  const recalled = useRef(-1);
  const recall = (by: number): boolean => {
    const sent = (view?.entries ?? []).flatMap((entry) => (entry.kind === "user" && entry.text ? [entry.text] : [])).reverse();
    if (text && text !== sent[recalled.current]) return false;
    const next = (text ? recalled.current : -1) + by;
    if (next < -1 || next >= sent.length) return false;
    recalled.current = next;
    setDraft(key, { text: sent[next] ?? "" });
    return true;
  };

  useLayoutEffect(() => {
    const area = field.current!;
    area.style.height = "0";
    area.style.height = `${Math.min(area.scrollHeight, window.innerHeight * 0.4)}px`;
  }, [text, next]);
  useEffect(() => {
    // On a phone, the keyboard would cover what the user wants to read.
    if (!isPhone) field.current?.focus();
  }, [key]);

  // What is typed after `/` at the start, or after `@`.
  const update = async (value: string, cursor: number) => {
    setDraft(key, { text: value });
    const before = value.slice(0, cursor);
    const slash = /^\/([\w-]*)$/.exec(before);
    if (slash) {
      const found = slashCommands(active, project).filter(({ name }) => name.startsWith(slash[1]!));
      setChosen(0);
      setSuggestions(
        found.map((command) => ({
          label: `/${command.name}`,
          description: command.description,
          pick: () => {
            setSuggestions([]);
            if (command.takesText) setDraft(key, { text: `/${command.name} ` });
            else {
              setDraft(key, { text: "" });
              command.run("");
            }
            field.current?.focus();
          },
        })),
      );
      return;
    }
    const mention = /(^|\s)@([^\s@]*)$/.exec(before);
    if (!mention || !folder) return setSuggestions([]);
    const query = mention[2]!;
    const paths = await call("workspace/find", { cwd: folder, query }).catch(() => []);
    // The user may have gone on typing.
    if (field.current?.value !== value) return;
    const put = (name: string) => () => {
      const start = before.slice(0, before.length - query.length - 1);
      setDraft(key, { text: `${start}${name} ${value.slice(cursor)}` });
      setSuggestions([]);
      field.current?.focus();
    };
    const shared = matching(own?.files ?? [], query).slice(0, 5);
    setChosen(0);
    setSuggestions([
      // Pony finds these by the sign in front of their name.
      ...shared.map(({ name, by_pony }) => ({ label: `@${name}`, description: by_pony ? "Made by Pony in this project" : "Your file in this project", pick: put(`@${name}`) })),
      ...paths.slice(0, 8).map((path) => ({ label: path, pick: put(path) })),
    ]);
  };

  const submit = async () => {
    const message = text.trim();
    if ((!message && attached === 0) || sending || !connected) return;
    setSuggestions([]);
    const command = /^\/([\w-]+)(?:\s+([\s\S]*))?$/.exec(message);
    if (command) {
      const known = slashCommands(active, project).find(({ name }) => name === command[1]);
      if (known) {
        setDraft(key, { text: "" });
        return known.run(command[2] ?? "");
      }
      return toast(`Pony has no command /${command[1]}. Type / to see all commands.`, true);
    }
    setSending(true);
    setDraft(key, emptyDraft);
    const sent = await sendMessage(message, { images, files });
    // Nothing that the user wrote gets lost.
    if (!sent) setDraft(key, { text: message, images, files });
    setSending(false);
  };

  const attach = async (list: Iterable<File>) => {
    for (const file of list) {
      const isImage = IMAGES.includes(file.type);
      const max = isImage ? MAX_IMAGE : MAX_FILE;
      if (file.size > max) {
        toast(`${file.name} is larger than ${max / 1024 / 1024} MB.`, true);
        continue;
      }
      let data: string;
      try {
        data = await readData(file);
      } catch {
        toast(`${file.name} cannot be read. A folder cannot be attached.`, true);
        continue;
      }
      const now = useStore.getState().drafts[key] ?? emptyDraft;
      const size = [...now.images, ...now.files].reduce((sum, { data }) => sum + data.length * 0.75, file.size);
      if (size > MAX_ALL) {
        toast(`With ${file.name}, the files of this message would be larger than ${MAX_ALL / 1024 / 1024} MB.`, true);
        continue;
      }
      if (isImage) setDraft(key, { images: [...now.images, { media_type: file.type, data }] });
      else setDraft(key, { files: [...now.files, { name: file.name, data }] });
    }
  };
  const paste = (event: ClipboardEvent) => {
    const pasted = [...event.clipboardData.files];
    if (pasted.length === 0) return;
    event.preventDefault();
    void attach(pasted);
  };
  const drop = (event: DragEvent) => {
    event.preventDefault();
    void attach(event.dataTransfer.files);
  };

  return (
    <div className="composer-area">
      <LocalBar model={useModel(view, folder)} />
      {suggestions.length > 0 && (
        <ul className="suggestions" role="listbox" id="suggestions" aria-label="Suggestions">
          {suggestions.map((suggestion, index) => (
            <li
              key={suggestion.label}
              id={`suggestion-${index}`}
              role="option"
              aria-selected={index === chosen}
              ref={(element) => {
                if (index === chosen) element?.scrollIntoView({ block: "nearest" });
              }}
              onPointerDown={(event) => {
                event.preventDefault();
                suggestion.pick();
              }}
            >
              <span>{suggestion.label}</span>
              {suggestion.description && <small>{suggestion.description}</small>}
            </li>
          ))}
        </ul>
      )}
      <form
        className="composer"
        onDragOver={(event) => event.preventDefault()}
        onDrop={drop}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        {attached > 0 && (
          <div className="attached">
            {images.map((image, index) => (
              <figure key={index}>
                <img src={`data:${image.media_type};base64,${image.data}`} alt={`Attached picture ${index + 1}`} />
                <IconButton
                  label="Remove the picture"
                  onClick={() => setDraft(key, { images: images.filter((_, at) => at !== index) })}
                >
                  <X size={12} />
                </IconButton>
              </figure>
            ))}
            {files.map((file, index) => (
              <figure key={`file ${index}`} className="file" title={file.name}>
                <FileText size={16} />
                <span className="cut">{file.name}</span>
                <IconButton label={`Remove ${file.name}`} onClick={() => setDraft(key, { files: files.filter((_, at) => at !== index) })}>
                  <X size={12} />
                </IconButton>
              </figure>
            ))}
          </div>
        )}
        <textarea
          id="prompt"
          ref={field}
          rows={1}
          aria-label="Message"
          aria-controls="suggestions"
          aria-activedescendant={suggestions.length > 0 ? `suggestion-${chosen}` : undefined}
          placeholder={
            working ? "Add something while Pony works" : next ? next : active ? "Reply" : "What should Pony do? Write / for commands, @ for files"
          }
          value={text}
          onChange={({ target }) => void update(target.value, target.selectionStart)}
          onBlur={() => setSuggestions([])}
          onPaste={paste}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing) return;
            if (suggestions.length > 0) {
              const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
              if (step) {
                event.preventDefault();
                setChosen((chosen + step + suggestions.length) % suggestions.length);
                return;
              }
              if (event.key === "Enter" || event.key === "Tab") {
                event.preventDefault();
                suggestions[chosen]?.pick();
                return;
              }
              if (event.key === "Escape") {
                event.stopPropagation();
                setSuggestions([]);
                return;
              }
            }
            const by = { ArrowUp: 1, ArrowDown: -1 }[event.key];
            const { selectionStart, selectionEnd, value } = event.currentTarget;
            // The arrows still move in a text of several lines.
            const atEdge = selectionStart === selectionEnd && !value.slice(...(by === 1 ? [0, selectionStart] : [selectionEnd])).includes("\n");
            if (by && atEdge && recall(by)) return event.preventDefault();
            if (event.key === "Tab" && !event.shiftKey && !event.ctrlKey && !event.altKey && next) {
              event.preventDefault();
              return takeNext();
            }
            if (event.key === "Tab" && event.shiftKey) {
              event.preventDefault();
              const modes = Object.keys(MODES) as Mode[];
              const mode = view?.mode ?? newDefaults(useStore.getState()).mode;
              setMode(modes[(modes.indexOf(mode) + 1) % modes.length]!);
            }
            if (event.key === "Enter" && !isPhone && !event.shiftKey && !event.ctrlKey && !event.metaKey) {
              event.preventDefault();
              void submit();
            }
          }}
        />
        <div className="composer-row">
          <Menu
            up
            label="Add"
            className="icon"
            button={<Plus size={18} />}
            items={[
              { label: "Attach files", hint: "Pictures, PDFs, texts and others", icon: <Paperclip size={15} />, onPick: () => picker.current?.click() },
              {
                label: "Commands and skills",
                icon: <Slash size={15} />,
                onPick: () => {
                  field.current?.focus();
                  void update("/", 1);
                },
              },
              ...(own && own.files.length > 0
                ? [
                    { heading: `From ${own.name}` },
                    ...own.files.slice(0, 6).map(({ name }) => ({ label: name, icon: <FileText size={15} />, onPick: () => mentionFile(key, name) })),
                    ...(own.files.length > 6 ? [{ label: "All files of the project", icon: <FolderKanban size={15} />, onPick: () => openProjects(own.id) }] : []),
                  ]
                : []),
            ]}
          />
          <input
            ref={picker}
            type="file"
            multiple
            hidden
            onChange={({ target }) => {
              void attach([...(target.files ?? [])]);
              target.value = "";
            }}
          />
          <span className="space" />
          {next && (
            <button type="button" className="take-next" title="Put the suggested message into the box" onClick={takeNext}>
              Use suggestion {!isPhone && <kbd>Tab</kbd>}
            </button>
          )}
          {working && !text.trim() && attached === 0 ? (
            <button
              type="button"
              className="send stop"
              title="Stop (Esc)"
              aria-label="Stop"
              onClick={() => active && void send(active, { type: "interrupt" })}
            >
              <Square size={13} fill="currentColor" />
            </button>
          ) : (
            <button
              type="submit"
              className="send"
              title="Send (Enter)"
              aria-label="Send"
              disabled={(!text.trim() && attached === 0) || sending || !connected}
            >
              <ArrowUp size={18} />
            </button>
          )}
        </div>
      </form>
      <Controls view={view} folder={projectFolder} />
    </div>
  );
}

/** The content of a file in Base64. */
export function readData(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      resolve(String(reader.result).split(",")[1] ?? "");
    };
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(file);
  });
}

/** The model of the session, or the one that a new session gets. */
function useModel(view: SessionView | undefined, folder: string | null): string {
  const own = useOwnProject();
  return useStore(({ active, sessions, projects, newModel }) => {
    if (active) return view?.model || sessions[active]?.model || "";
    return newModel ?? own?.model ?? (folder ? projects[folder]?.model : undefined) ?? "";
  });
}

function Controls({ view, folder }: { view?: SessionView; folder: string | null }) {
  const state = useStore();
  const { active, sessions, projects, projectList, newEffort } = state;
  const own = useOwnProject();
  const defaults = newDefaults(state);
  const project = folder ? projects[folder] : undefined;
  const session = active ? sessions[active] : undefined;
  const mode = active ? (view?.lastSeq ? view.mode : (session?.mode ?? "ask")) : defaults.mode;
  const model = useModel(view, folder);
  const effort = active ? (view?.lastSeq ? view.effort : session?.effort) : (newEffort ?? own?.effort ?? project?.effort);
  const known = project?.models ?? [];
  const models = known.some(({ id }) => id === model) || !model ? known : [{ id: model, name: model, efforts: [] }, ...known];
  const efforts = models.find(({ id }) => id === model)?.efforts;
  const shownEfforts = efforts?.length ? efforts : (Object.keys(EFFORTS) as Effort[]);

  const folders = [...new Set(Object.values(sessions).toSorted((a, b) => b.updated_ms - a.updated_ms).map(({ cwd }) => cwd))];
  if (folder && !folders.includes(folder)) folders.unshift(folder);
  // Those of a project are in the list with its name.
  const loose = folders.filter((cwd) => (!own && cwd === folder) || !Object.values(projectList).some((project) => project.cwd === cwd));
  const latest = Object.values(projectList).sort((a, b) => a.name.localeCompare(b.name));
  const folderItems: MenuItem[] = [
    ...(latest.length > 0 ? [{ heading: "Projects" }] : []),
    ...latest.map(({ id, name, cwd }) => ({
      label: name,
      hint: cwd,
      icon: <FolderKanban size={15} />,
      checked: id === own?.id,
      onPick: () => chooseProject(id),
    })),
    ...(latest.length > 0 && loose.length > 0 ? [{ heading: "Folders" }] : []),
    ...loose.slice(0, 10).map((cwd) => ({
      label: folderName(cwd),
      hint: cwd,
      checked: !own && cwd === folder,
      onPick: () => chooseFolder(cwd),
    })),
    ...(latest.length + loose.length > 0 && !isPhone ? ["line" as const] : []),
    ...(isPhone
      ? []
      : [
          { label: "Open another folder", icon: <Folder size={15} />, onPick: () => void pickFolder() },
          { label: "New project", icon: <FolderKanban size={15} />, onPick: () => openProjects("new") },
        ]),
    ...(folder && project && !isPhone
      ? [
          {
            label: "Trust the settings in this folder",
            hint: "Its hooks and MCP servers can start, and it can allow tool calls",
            checked: project.trusted,
            onPick: () => void trust(folder, !project.trusted),
          },
        ]
      : []),
  ];
  const used = view?.contextUsed || session?.context_tokens || 0;
  const limit = session?.context_limit;
  const usedText = `${shortNumber(used)}${limit ? ` of ${shortNumber(limit)}` : ""}`;
  return (
    <div className="controls">
      {active ? (
        // In a wide window, the title says it.
        <span className="control still narrow-only" title={session?.copy ?? folder ?? ""}>
          {own ? <FolderKanban size={14} /> : <Folder size={14} />}
          <span className="cut">
            {own?.name ?? (folder && folderName(folder))}
            {session?.copy && ", a copy"}
          </span>
        </span>
      ) : (
        <Menu
          up
          label="Project or folder"
          className="control"
          button={
            <>
              {own ? <FolderKanban size={14} /> : <Folder size={14} />} <span className="cut">{own?.name ?? (folder ? folderName(folder) : "Choose a folder")}</span> <ChevronDown size={13} />
            </>
          }
          items={folderItems}
        />
      )}
      {!active && folder && (
        <button
          type="button"
          className={`control toggle ${defaults.copy ? "on" : ""}`}
          aria-pressed={defaults.copy}
          title="The session works in its own copy of the project, on its own branch. The project changes when you bring the work in"
          onClick={() => setOwnCopy(!defaults.copy)}
        >
          <Copy size={14} /> Own copy
        </button>
      )}
      <Menu
        up
        id="mode-menu"
        label="Permission mode (Ctrl+Shift+M)"
        className={`control mode-${mode}`}
        button={
          <>
            {MODES[mode][0]} <ChevronDown size={13} />
          </>
        }
        items={(Object.keys(MODES) as Mode[]).map((value) => ({
          label: MODES[value][0],
          hint: MODES[value][1],
          checked: value === mode,
          onPick: () => setMode(value),
        }))}
      />
      <span className="space" />
      <Menu
        up
        end
        id="model-menu"
        label="Model and effort (Ctrl+Shift+I)"
        className="control"
        button={
          <>
            <span className="model-name">{model || "Model"}</span>
            {effort && <span className="effort">{EFFORTS[effort]}</span>} <ChevronDown size={13} />
          </>
        }
        items={[
          { heading: "Model" },
          ...models.map(({ id, name }) => ({
            label: name,
            checked: id === model,
            onPick: () => configure({ model: id }),
          })),
          { heading: "Effort" },
          ...shownEfforts.map((value) => ({
            label: EFFORTS[value],
            checked: value === effort,
            onPick: () => configure({ effort: value }),
          })),
          ...(isPhone ? [] : ["line" as const, { label: "Set up models", icon: <Settings2 size={15} />, onPick: () => openSettings("models") }]),
        ]}
      />
      {active && (used > 0 || limit) && (
        <button type="button" className="control" aria-label={`${usedText} tokens of context used`} title={`What fills the context: ${usedText} tokens`} onClick={() => useStore.setState({ contextOpen: true })}>
          {limit ? (
            <>
              <Meter share={used / limit} /> {Math.round((used / limit) * 100)}%
            </>
          ) : (
            shortNumber(used)
          )}
        </button>
      )}
    </div>
  );
}
