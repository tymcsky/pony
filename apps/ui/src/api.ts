// Everything the interface can ask for. The messages about sessions go to Pony's background
// process. The app itself answers the ones about a project's files and terminals.
import type {
  AgentFiles,
  CommandOutput,
  ContextUse,
  Command,
  Effort,
  EventEnvelope,
  FileData,
  KeyInfo,
  LocalStatus,
  Missed,
  Mode,
  ModelFile,
  PhoneLink,
  PhoneStatus,
  Project,
  ProjectInfo,
  PullStatus,
  ScheduledTask,
  ServerCommand,
  ServerInfo,
  SessionInfo,
  SettingsInfo,
  TaskText,
} from "./protocol.gen";

export type * from "./protocol.gen";

/** Whether the desktop app keeps this computer awake. */
export interface AwakeStatus {
  enabled: boolean;
  /** Why the computer can still fall asleep, although that is on. */
  problem: string | null;
}

export type Scope = "uncommitted" | "branch";

export interface FileChange {
  path: string;
  old_path?: string | null;
  status: "added" | "modified" | "deleted" | "renamed";
  added: number;
  removed: number;
  binary: boolean;
  patch?: string | null;
}

export interface Changes {
  repository: boolean;
  branch?: string | null;
  base?: string | null;
  files: FileChange[];
  omitted: number;
}

export interface FileEntry {
  name: string;
  path: string;
  is_folder: boolean;
  ignored: boolean;
}

export interface FileContent {
  path: string;
  size: number;
  text?: string | null;
  image?: string | null;
  version: string;
}

export interface ProgramCommand {
  program: string;
  args: string[];
  env: Record<string, string>;
}

export interface Launch {
  name: string;
  command: ProgramCommand;
  cwd: string;
  url?: string | null;
  source: string;
}

/** An editor that is installed on this computer. */
export interface Editor {
  id: string;
  name: string;
}

export interface TerminalInfo {
  terminal_id: string;
  cwd: string;
  title: string;
}

export interface SettingChange {
  /** The names on the way to the setting. */
  path: string[];
  /** `null` removes it, so that the default counts. */
  value: unknown;
}

export interface AgentText {
  name: string;
  description: string;
  instructions: string;
  model?: string | null;
  tools?: string[] | null;
}

/** What the user can change about a project. */
export type ProjectText = Omit<Project, "id" | "created_ms" | "folder" | "files">;

/** Each method with its parameters and its result. */
export interface Methods {
  "sessions/list": [{ cwd?: string }, SessionInfo[]];
  "sessions/start": [
    { cwd: string; model?: string | null; effort?: Effort | null; mode?: Mode; copy?: boolean; project?: string | null },
    SessionInfo,
  ];
  "sessions/open": [{ session_id: string }, SessionInfo];
  "sessions/subscribe": [{ session_id: string; after: number }, Missed];
  "sessions/unsubscribe": [{ session_id: string }, unknown];
  "sessions/send": [{ session_id: string; command: Command }, unknown];
  "sessions/output": [{ session_id: string; id: number; seen?: number | null }, CommandOutput];
  "sessions/context": [{ session_id: string }, ContextUse];
  "sessions/branch": [{ session_id: string; name?: string }, SessionInfo];
  /** Into a project, or out of the one that they are in. */
  "sessions/move": [{ session_ids: string[]; project?: string | null }, unknown];
  "sessions/archive": [{ session_id: string; archived: boolean }, unknown];
  /** `null` if the project is not on GitHub. */
  "pulls/look": [{ session_id: string }, PullStatus | null];
  /** Turns fixes and the merge on or off. What is missing stays as it is. */
  "pulls/follow": [{ session_id: string; fix?: boolean; merge?: boolean }, PullStatus | null];
  "projects/list": [Record<string, never>, Project[]];
  "projects/save": [{ id?: string | null; project: ProjectText }, Project];
  "projects/delete": [{ id: string }, unknown];
  "projects/add_file": [{ id: string; file: FileData }, Project];
  "projects/delete_file": [{ id: string; path: string }, Project];
  /** What Pony knows about a folder. */
  "project/info": [{ cwd: string }, ProjectInfo];
  "project/trust": [{ cwd: string; trusted: boolean }, unknown];
  /** Tries to reach the background process at once. */
  "daemon/retry": [Record<string, never>, unknown];
  /** Stops a background process of another version, so that the right one can start. */
  "daemon/restart": [Record<string, never>, unknown];

  "settings/read": [Record<string, never>, SettingsInfo];
  "settings/change": [{ version: string; changes: SettingChange[] }, SettingsInfo];
  "settings/write": [{ version: string; text: string }, SettingsInfo];
  "settings/keys": [Record<string, never>, KeyInfo[]];
  "settings/save_key": [{ service: string; key?: string | null }, KeyInfo[]];
  "settings/check_server": [
    { provider?: string | null; base_url?: string | null; api_key_env?: string | null; key?: string | null },
    ServerInfo,
  ];
  "settings/check_mcp": [{ name: string }, string[]];
  "settings/mcp_sign_in": [{ name: string }, unknown];
  "settings/mcp_sign_out": [{ name: string }, unknown];
  "settings/agents": [{ cwd?: string | null }, AgentFiles];
  "settings/save_agent": [{ file?: string | null; agent: AgentText }, AgentFiles];
  "settings/delete_agent": [{ file: string }, AgentFiles];
  "local/status": [Record<string, never>, LocalStatus];
  "local/start": [{ name: string }, unknown];
  "local/stop": [{ name: string }, unknown];
  "local/log": [{ name: string }, string];
  "local/files": [Record<string, never>, ModelFile[]];
  "local/read_command": [{ script?: string; text?: string }, ServerCommand];

  "phones/status": [Record<string, never>, PhoneStatus];
  "phones/enable": [{ enabled: boolean }, PhoneStatus];
  "phones/pair": [Record<string, never>, PhoneLink];
  "phones/remove": [{ id: string }, PhoneStatus];

  "awake/status": [Record<string, never>, AwakeStatus];
  "awake/enable": [{ enabled: boolean }, AwakeStatus];

  "schedule/list": [Record<string, never>, ScheduledTask[]];
  "schedule/save": [{ id?: string | null; task: TaskText }, ScheduledTask[]];
  "schedule/enable": [{ id: string; enabled: boolean }, ScheduledTask[]];
  "schedule/run": [{ id: string }, ScheduledTask[]];
  "schedule/delete": [{ id: string }, ScheduledTask[]];

  "workspace/changes": [{ cwd: string; scope: Scope }, Changes];
  "workspace/list": [{ cwd: string; path: string }, FileEntry[]];
  "workspace/read": [{ cwd: string; path: string }, FileContent];
  "workspace/write": [{ cwd: string; path: string; text: string; version: string }, string];
  "workspace/find": [{ cwd: string; query: string }, string[]];
  "workspace/launches": [{ cwd: string }, Launch[]];

  "editor/list": [Record<string, never>, Editor[]];
  /** `editor` is the `id` of one of them, or the path of any program. */
  "editor/open": [{ cwd: string; path: string; line?: number | null; editor: string }, unknown];

  "terminal/open": [
    {
      cwd: string;
      /** A folder in the project, for a command that does not run at its top. */
      folder?: string;
      cols: number;
      rows: number;
      title?: string;
      command?: ProgramCommand;
    },
    TerminalInfo,
  ];
  "terminal/list": [Record<string, never>, TerminalInfo[]];
  "terminal/attach": [{ terminal_id: string }, { text: string; end: number }];
  "terminal/write": [{ terminal_id: string; text: string }, unknown];
  "terminal/resize": [{ terminal_id: string; cols: number; rows: number }, unknown];
  "terminal/close": [{ terminal_id: string }, unknown];

  "app/pick_folder": [Record<string, never>, string | null];
  /** Only shows files with these endings. */
  "app/pick_file": [{ title: string; kind: string; extensions: string[] }, string | null];
  "app/open_url": [{ url: string }, unknown];
  "app/notify": [{ title: string; body: string }, unknown];
  /** Opens a file with the program that the user has for it, if it only shows something. */
  "app/open_file": [{ cwd: string; path: string }, unknown];
  "app/reveal": [{ cwd: string; path: string }, unknown];
  /** Whether Pony's background process starts when the user signs in to the computer. */
  "app/start_at_login": [{ enabled: boolean }, unknown];

  // Only on a phone.
  "app/state": [Record<string, never>, Connection];
  "app/pair": [{ link: string }, Connection];
  "app/unpair": [Record<string, never>, Connection];
  /** The text of a code, or `null` if the user went back. */
  "app/scan": [Record<string, never>, string | null];
  "app/allow_notifications": [Record<string, never>, unknown];
  "app/notification_settings": [Record<string, never>, unknown];
  "app/copy": [{ text: string }, unknown];
  /** The bars of the phone take the color of the page. */
  "app/theme": [{ dark: boolean }, unknown];
  /** Whether Android lets the app work in the background. */
  "app/background": [Record<string, never>, boolean];
  "app/allow_background": [Record<string, never>, unknown];
}

export interface Connection {
  connected: boolean;
  error?: string | null;
  /** Whether a background process of another version runs. */
  other_version?: boolean;
  /** The computer that a phone is paired with. */
  computer?: string | null;
}

export type Notification =
  | { method: "event"; params: EventEnvelope }
  | { method: "sessions/changed"; params: SessionInfo }
  | { method: "connection"; params: Connection }
  /** The user picked a notification of the phone. */
  | { method: "open"; params: { session_id: string } }
  | {
      method: "terminal";
      params:
        | { type: "output"; terminal_id: string; text: string; end: number }
        | { type: "exited"; terminal_id: string; code: number };
    };

export interface Backend {
  call<M extends keyof Methods>(method: M, params: Methods[M][0]): Promise<Methods[M][1]>;
  /** Called once, before the first call. */
  listen(handler: (notification: Notification) => void): Promise<void>;
}
