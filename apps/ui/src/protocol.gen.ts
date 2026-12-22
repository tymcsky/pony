// Written by `npm run protocol`. Change crates/pony-protocol instead.

/**
 * Something a client asks the engine to do.
 */
export type Command =
  | {
      type: "send_message";
      text: string;
      images?: ImageData[];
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
      type: "redo";
    }
  | {
      type: "compact";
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
 * What the agent may do without asking.
 */
export type Mode = "ask" | "accept_edits" | "plan";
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
      type: "thread_archived";
      archived: boolean;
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
       * The files as they were just before.
       */
      before: string;
      /**
       * Whether the last turn was also taken out of the conversation.
       */
      conversation: boolean;
      redo: boolean;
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

export interface Protocol {
  Command: Command;
  EventEnvelope: EventEnvelope;
  SessionInfo: SessionInfo;
  ProjectInfo: ProjectInfo;
  Missed: Missed;
}
export interface ImageData {
  media_type: string;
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
 * A session, as a list shows it.
 */
export interface SessionInfo {
  session_id: string;
  cwd: string;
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
}
export interface BackgroundCommand {
  id: number;
  title: string;
  /**
   * How it ended. `None` while it runs.
   */
  end?: string | null;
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
 * The events that a client had not seen when it subscribed.
 */
export interface Missed {
  events: EventEnvelope[];
}
