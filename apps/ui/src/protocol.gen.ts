// Written by `npm run protocol`. Change crates/pony-protocol instead.

/**
 * Something a client asks the engine to do.
 */
export type Command =
  | {
      type: "send_message";
      text: string;
      images?: ImageData[];
      /**
       * Other files. Pony puts copies of them into the project, where the agent can read them.
       */
      files?: FileData[];
    }
  | {
      type: "interrupt";
    }
  | {
      type: "resolve_approval";
      approval_id: string;
      decision: Decision;
    }
  | {
      type: "configure";
      model?: string | null;
      effort?: Effort | null;
    }
  | {
      type: "rename";
      name: string;
    }
  | {
      type: "mark_finding";
      /**
       * The call that reported it.
       */
      item_id: string;
      /**
       * Its place in the list of that call, from 0.
       */
      index: number;
      mark: FindingMark;
    }
  | {
      type: "set_mode";
      mode: Mode;
    }
  | {
      type: "undo";
      /**
       * Also forget the turn, so that the model does not know about it any more.
       */
      conversation: boolean;
    }
  | {
      type: "go_back";
      turn_id: string;
      /**
       * Bring back the project's files.
       */
      files: boolean;
      /**
       * Forget that turn and all later ones, so that the model does not know about them.
       */
      conversation: boolean;
    }
  | {
      type: "redo";
    }
  | {
      type: "compact";
    }
  | {
      type: "ask_aside";
      text: string;
    }
  | {
      type: "end_aside";
    }
  | {
      type: "bring_back";
    }
  | {
      type: "stop_background";
      id: number;
    }
  | {
      type: "message_agent";
      name: string;
      text: string;
    }
  | {
      type: "stop_agent";
      name: string;
    };
/**
 * The answer to an approval request.
 */
export type Decision =
  | {
      type: "allow";
    }
  | {
      type: "allow_for_session";
    }
  | {
      type: "deny";
      reason?: string | null;
    }
  | {
      type: "answer";
      text: string;
    };
/**
 * How much work the model puts into an answer.
 */
export type Effort = "low" | "medium" | "high" | "xhigh" | "max";
/**
 * What the user decided about a finding of a review.
 */
export type FindingMark = "dismissed" | "open" | "sent";
/**
 * What the agent may do without asking.
 */
export type Mode = "ask" | "accept_edits" | "plan" | "auto";
export type Event =
  | {
      type: "thread_started";
      cwd: string;
      model: string;
      effort: Effort;
      resumed: boolean;
    }
  | {
      type: "thread_renamed";
      name: string;
    }
  | {
      type: "finding_marked";
      item_id: string;
      index: number;
      mark: FindingMark;
    }
  | {
      type: "thread_archived";
      archived: boolean;
    }
  | {
      type: "thread_moved";
      project?: string | null;
    }
  | {
      type: "thread_configured";
      model: string;
      effort: Effort;
    }
  | {
      type: "mode_changed";
      mode: Mode;
    }
  | {
      type: "checkpoint_saved";
      checkpoint: Checkpoint;
    }
  | {
      type: "compacted";
      summary: string;
    }
  | {
      type: "files_restored";
      /**
       * The files that changed, as paths in the project.
       */
      files: string[];
      /**
       * The files as they were just before. Empty if only the conversation went back.
       */
      before: string;
      /**
       * Whether the turn and all later ones were also taken out of the conversation.
       */
      conversation: boolean;
      redo: boolean;
      /**
       * The turn that the session went back to the start of. Without it, that is the last one.
       */
      turn_id?: string | null;
    }
  | {
      type: "copy_merged";
      /**
       * The files that changed, as paths from the top of the repository.
       */
      files: string[];
      /**
       * Whether the project changed in the same places of these files. Then only the copy has
       * both versions, and the project is as before.
       */
      conflicts: boolean;
    }
  | {
      type: "turn_started";
      turn_id: string;
    }
  | {
      type: "item_started";
      item: Item;
    }
  | {
      type: "item_delta";
      item_id: string;
      text: string;
    }
  | {
      type: "item_completed";
      item: Item;
    }
  | {
      type: "activity";
      message: string;
    }
  | {
      type: "approval_requested";
      approval: Approval;
    }
  | {
      type: "approval_resolved";
      approval_id: string;
      decision: Decision;
    }
  | {
      type: "agent_changed";
      agent: AgentInfo;
    }
  | {
      type: "agent_activity";
      name: string;
      message: string;
    }
  | {
      type: "usage_updated";
      model: string;
      usage: Usage1;
      /**
       * `None` if the price of the model is not known.
       */
      cost_usd?: number | null;
      /**
       * Whether the request was not a step of the conversation, such as one of the side chat.
       */
      aside?: boolean;
    }
  | {
      type: "aside_changed";
      aside: Aside;
    }
  | {
      type: "aside_delta";
      id: string;
      text: string;
    }
  | {
      type: "suggested";
      /**
       * What they could write next in this session.
       */
      next?: string | null;
      /**
       * Other work, which can start in a session of its own.
       */
      tasks?: FollowUp[];
    }
  | {
      type: "notice";
      level: NoticeLevel;
      message: string;
    }
  | {
      type: "turn_completed";
      turn_id: string;
      status: TurnStatus;
      usage: Usage1;
      cost_usd?: number | null;
    };
export type Item = {
  id: string;
} & Item1;
export type Item1 =
  | {
      kind: "user_message";
      text: string;
      images: number;
      /**
       * The names of the other files that came with it.
       */
      files?: string[];
    }
  | {
      kind: "agent_message";
      text: string;
    }
  | {
      kind: "reasoning";
      text: string;
    }
  | {
      kind: "tool_call";
      tool: string;
      /**
       * One line that says what the call does, such as `cargo test`.
       */
      title: string;
      input: unknown;
      status: ToolStatus;
      output: string;
      /**
       * A unified diff, for a call that changes a file.
       */
      diff?: string | null;
    };
export type ToolStatus = "running" | "succeeded" | "failed" | "denied" | "cancelled";
export type AgentState = ("working" | "done" | "failed" | "stopped") | "waiting";
export type AsideState = "working" | "done" | "failed" | "stopped";
export type NoticeLevel = "info" | "warning" | "error";
export type TurnStatus =
  | {
      type: "completed";
    }
  | {
      type: "interrupted";
    }
  | {
      type: "failed";
      message: string;
    };
export type SessionState = ("idle" | "working") | "needs_you";
export type PullState =
  | ("merged" | "closed" | "draft" | "changes_requested" | "ready")
  | "conflicts"
  | "failing"
  | "checking"
  | "behind"
  | "blocked"
  | "unknown";
export type CheckState = "waiting" | "passed" | "failed";
export type LocalState = ("stopped" | "running") | "starting";
/**
 * When a task runs, in the time of this computer.
 */
export type When =
  | {
      type: "once";
      /**
       * Such as `2026-12-24T09:00`.
       */
      at: string;
    }
  | {
      type: "daily";
      /**
       * Such as `09:00`.
       */
      time: string;
      /**
       * Empty for all days.
       */
      days?: Day[];
    }
  | {
      type: "every";
      minutes: number;
    };
export type Day = "mon" | "tue" | "wed" | "thu" | "fri" | "sat" | "sun";

export interface Protocol {
  Command: Command;
  EventEnvelope: EventEnvelope;
  SessionInfo: SessionInfo;
  ProjectInfo: ProjectInfo;
  CommandOutput: CommandOutput;
  ContextUse: ContextUse;
  Missed: Missed;
  SettingsInfo: SettingsInfo;
  KeyInfo: KeyInfo;
  ServerInfo: ServerInfo;
  AgentFiles: AgentFiles;
  LocalStatus: LocalStatus;
  ModelFile: ModelFile;
  ServerCommand: ServerCommand;
  PhoneStatus: PhoneStatus;
  PhoneLink: PhoneLink;
  PullStatus: PullStatus;
  ScheduledTask: ScheduledTask;
  Project: Project;
}
export interface ImageData {
  media_type: string;
  /**
   * Base64, without line breaks.
   */
  data: string;
}
/**
 * A file of any kind that the user attached.
 */
export interface FileData {
  /**
   * Without a folder.
   */
  name: string;
  /**
   * Base64, without line breaks.
   */
  data: string;
}
/**
 * An event with its place in the thread's history.
 */
export interface EventEnvelope {
  thread_id: string;
  seq: number;
  at_ms: number;
  event: Event;
}
/**
 * The state of the project before a turn.
 */
export interface Checkpoint {
  /**
   * Names the saved files. `None` if they could not be saved.
   */
  files?: string | null;
  /**
   * How many messages the conversation had.
   */
  messages: number;
}
/**
 * A tool call that waits for the user.
 */
export interface Approval {
  id: string;
  item_id: string;
  tool: string;
  title: string;
  /**
   * Exactly what would run or change: the whole command, or the diff.
   */
  detail: string;
  /**
   * Why the call was not allowed automatically.
   */
  reason: string;
  /**
   * What [`Decision::AllowForSession`] would allow. `None` if it is not offered.
   */
  session_scope?: string | null;
  /**
   * The call is a question to the user, who can pick one of these with [`Decision::Answer`].
   */
  choices?: string[];
  /**
   * The sub-agent that made the call. `None` if it was the thread itself.
   */
  agent?: string | null;
}
/**
 * A sub-agent. It is a thread of its own that reports to the thread which started it.
 */
export interface AgentInfo {
  /**
   * The identifier of its thread.
   */
  id: string;
  /**
   * What the other agent and the user call it. No two agents of a thread have the same name.
   */
  name: string;
  kind: string;
  /**
   * The first line of its task.
   */
  task: string;
  state: AgentState;
  usage: Usage;
  cost_usd: number;
  /**
   * Whether a model without a known price was used, so that the cost is too low.
   */
  cost_incomplete: boolean;
  /**
   * The folder with its own copy of the project. `None` if it works in the project itself.
   */
  copy?: string | null;
  /**
   * Its model. `None` if that is the one of the session.
   */
  model?: string | null;
}
/**
 * Everything it has used so far.
 */
export interface Usage {
  /**
   * Input tokens that were neither read from nor written to the cache.
   */
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
}
/**
 * Tokens used by one or more requests.
 */
export interface Usage1 {
  /**
   * Input tokens that were neither read from nor written to the cache.
   */
  input: number;
  output: number;
  cache_read: number;
  cache_write: number;
}
/**
 * A question in the side chat.
 */
export interface Aside {
  id: string;
  question: string;
  /**
   * The whole answer, or what went wrong. Empty while it is being written.
   */
  answer: string;
  state: AsideState;
}
/**
 * Work that the agent came across and that was not part of the request.
 */
export interface FollowUp {
  title: string;
  /**
   * The first message of a session that does it. It does not need the conversation.
   */
  prompt: string;
}
/**
 * A session, as a list shows it.
 */
export interface SessionInfo {
  session_id: string;
  /**
   * The project folder.
   */
  cwd: string;
  /**
   * The folder with the session's own copy of the project. `None` if it works in the project
   * itself.
   */
  copy?: string | null;
  /**
   * The [`Project`] that it belongs to. That can be deleted by now.
   */
  project?: string | null;
  name?: string | null;
  /**
   * The start of the first message.
   */
  preview: string;
  created_ms: number;
  updated_ms: number;
  /**
   * Whether the background process holds the session. If not, it has to be opened first.
   */
  loaded: boolean;
  archived: boolean;
  state: SessionState;
  model: string;
  effort: Effort;
  mode: Mode;
  usage: Usage1;
  cost_usd: number;
  /**
   * Whether a model without a known price was used, so that the cost is too low.
   */
  cost_incomplete: boolean;
  /**
   * How many tokens the conversation has.
   */
  context_tokens: number;
  /**
   * How many tokens the model can take, once that is known.
   */
  context_limit?: number | null;
  agents: AgentInfo[];
  /**
   * Empty if the session is not loaded, because such commands end with it.
   */
  background: BackgroundCommand[];
  /**
   * `None` if the project is not on GitHub, or as long as that is not known.
   */
  github?: PullStatus | null;
}
export interface BackgroundCommand {
  id: number;
  title: string;
  /**
   * How it ended. `None` while it runs.
   */
  end?: string | null;
}
/**
 * What is known about the pull request of a session's branch.
 */
export interface PullStatus {
  /**
   * Whether the main branch is checked out, which has no pull request.
   */
  on_main: boolean;
  pull?: PullRequest | null;
  /**
   * Why Pony could not look, as a message for the user.
   */
  problem?: string | null;
  /**
   * What Pony last did about the pull request, or why it waits.
   */
  note?: string | null;
  /**
   * Whether the agent fixes failed checks, review comments and conflicts.
   */
  fix: boolean;
  /**
   * Whether Pony merges once everything is ready.
   */
  merge: boolean;
  /**
   * Whether the agent works on such a fix now.
   */
  fixing: boolean;
}
export interface PullRequest {
  number: number;
  title: string;
  url: string;
  /**
   * The branch that it goes into.
   */
  base: string;
  state: PullState;
  checks: Check[];
}
export interface Check {
  name: string;
  state: CheckState;
  url?: string | null;
}
export interface ProjectInfo {
  cwd: string;
  /**
   * `None` if the settings have to name a model and do not.
   */
  model?: string | null;
  effort: Effort;
  /**
   * The models that Pony knows. A provider can have others.
   */
  models: ModelChoice[];
  skills: SkillChoice[];
  trusted: boolean;
  /**
   * Whether commands run in a sandbox.
   */
  sandboxed: boolean;
  network_blocked: boolean;
  warnings: string[];
}
export interface ModelChoice {
  id: string;
  name: string;
  efforts: Effort[];
}
export interface SkillChoice {
  name: string;
  description: string;
}
/**
 * What a command in the background has printed so far.
 */
export interface CommandOutput {
  /**
   * The end of it. `None` if the client has it already.
   */
  text?: string | null;
  /**
   * How many bytes the command printed in all.
   */
  printed: number;
  /**
   * Whether the start is missing in `text`.
   */
  is_cut: boolean;
  /**
   * How the command ended. `None` while it runs.
   */
  end?: string | null;
}
/**
 * What fills the context of a session.
 */
export interface ContextUse {
  /**
   * How many tokens the conversation has.
   */
  used: number;
  /**
   * How many tokens the model can take, once that is known.
   */
  limit?: number | null;
  /**
   * The largest first. Servers only say how many tokens there are in all, so how they are shared
   * out is an estimate from the length of the texts.
   */
  parts: ContextPart[];
}
export interface ContextPart {
  name: string;
  tokens: number;
}
/**
 * The events that a client had not seen when it subscribed.
 */
export interface Missed {
  events: EventEnvelope[];
}
/**
 * The user's own settings file.
 */
export interface SettingsInfo {
  path: string;
  text: string;
  /**
   * Differs after each change of the file.
   */
  version: string;
  /**
   * What is set in the file, in its own structure.
   */
  values: {
    [k: string]: unknown;
  };
  /**
   * Why Pony cannot use the file.
   */
  problem?: string | null;
}
export interface KeyInfo {
  /**
   * `anthropic`, `openai`, or `server` and an address.
   */
  service: string;
  /**
   * Where the key comes from that is used now.
   */
  source:
    | {
        type: "none";
      }
    | {
        type: "saved";
      }
    | {
        type: "variable";
        name: string;
      };
}
/**
 * What a server says about itself.
 */
export interface ServerInfo {
  /**
   * Empty if it has no list.
   */
  models: string[];
  /**
   * How many tokens one conversation can have, if it says so.
   */
  context?: number | null;
  /**
   * How many requests it takes at once.
   */
  slots?: number | null;
  /**
   * The file of the model, which only llama-server names.
   */
  model_file?: string | null;
}
export interface AgentFiles {
  agents: AgentFile[];
  warnings: string[];
}
/**
 * An agent of the user, as its file describes it.
 */
export interface AgentFile {
  file: string;
  name: string;
  description: string;
  instructions: string;
  /**
   * `None` for the one of all agents.
   */
  model?: string | null;
  /**
   * `None` for all tools.
   */
  tools?: string[] | null;
  /**
   * Whether it is in Pony's own folder. Pony does not change the files of others.
   */
  editable: boolean;
}
export interface LocalStatus {
  models: LocalModel[];
  /**
   * Where llama-server is, if Pony finds it.
   */
  llama_server?: string | null;
  gpu?: Gpu | null;
}
/**
 * A model with a server that Pony can start.
 */
export interface LocalModel {
  name: string;
  url: string;
  state: LocalState;
  /**
   * How many tokens one conversation can have, while it runs.
   */
  context?: number | null;
  /**
   * How many conversations it works on at once, while it runs.
   */
  slots?: number | null;
  /**
   * What runs at its address instead of it.
   */
  instead?: string | null;
  /**
   * Why it ended by itself.
   */
  problem?: string | null;
  /**
   * The names that its server has, if it runs but has no model with the name in the settings.
   */
  offers?: string[] | null;
}
export interface Gpu {
  name: string;
  used_mb: number;
  total_mb: number;
}
export interface ModelFile {
  name: string;
  path: string;
  bytes: number;
}
/**
 * What Pony makes of a command that starts a server.
 */
export interface ServerCommand {
  /**
   * Where a name for the model can come from: a file, or the name that the server has for it.
   */
  name: string;
  /**
   * The table of the model for the settings.
   */
  table: {
    [k: string]: unknown;
  };
  /**
   * What the user should know about this server.
   */
  notes: string[];
}
/**
 * The phones that can use Pony on this computer.
 */
export interface PhoneStatus {
  enabled: boolean;
  /**
   * Whether phones in other networks find this computer.
   */
  reachable: boolean;
  /**
   * Why phones cannot connect, although that is on.
   */
  problem?: string | null;
  phones: PhoneInfo[];
}
export interface PhoneInfo {
  id: string;
  name: string;
  paired_ms: number;
  /**
   * When it was connected last.
   */
  seen_ms: number;
  connected: boolean;
}
/**
 * What a phone scans to be paired.
 */
export interface PhoneLink {
  link: string;
  /**
   * The link as a QR code: one text for each row, with `1` for each dark square.
   */
  code: string[];
  /**
   * It works once, and only until then.
   */
  expires_ms: number;
}
export interface ScheduledTask {
  id: string;
  task: TaskText;
  enabled: boolean;
  /**
   * `None` if it is paused, or if there is no other time.
   */
  next_ms?: number | null;
  /**
   * Why it has not started yet, although its time has come.
   */
  waits?: string | null;
  /**
   * The latest ones, the last one first.
   */
  runs: TaskRun[];
}
/**
 * What a scheduled task does, and when.
 */
export interface TaskText {
  /**
   * The sessions of the task get this name.
   */
  name: string;
  /**
   * The message that each session starts with.
   */
  prompt: string;
  cwd: string;
  /**
   * The [`Project`] that the sessions belong to.
   */
  project?: string | null;
  when: When;
  /**
   * `None` for the one of the project.
   */
  model?: string | null;
  effort?: Effort | null;
  /**
   * What the agent may do without asking.
   */
  mode?: "ask" | "accept_edits" | "plan" | "auto";
  /**
   * Whether each session gets its own copy of the project.
   */
  copy?: boolean;
  /**
   * Whether Pony may start the model if it is on this computer and does not run. Otherwise the
   * task waits until the user has started it.
   */
  start_model?: boolean;
}
export interface TaskRun {
  at_ms: number;
  /**
   * `None` if there is no session, because of `problem`.
   */
  session_id?: string | null;
  problem?: string | null;
}
/**
 * A project of the user, which groups sessions and what they share.
 */
export interface Project {
  id: string;
  name: string;
  /**
   * The folder that its sessions work in.
   */
  cwd: string;
  /**
   * What each new session is told.
   */
  instructions?: string;
  /**
   * The rest is how new sessions start. `None` for what counts without a project.
   */
  model?: string | null;
  effort?: Effort | null;
  mode?: Mode | null;
  /**
   * Whether each session gets its own copy of the folder.
   */
  copy?: boolean;
  created_ms: number;
  /**
   * Where its files are. This is not the folder that the sessions work in.
   */
  folder: string;
  files: ProjectFile[];
}
export interface ProjectFile {
  /**
   * From the folder of the project, with `/`.
   */
  path: string;
  name: string;
  bytes: number;
  changed_ms: number;
  /**
   * Whether the agent saved it as an artifact. Otherwise the user added it.
   */
  by_pony: boolean;
}
