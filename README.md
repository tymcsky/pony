# Poney

A coding agent for the terminal, written in Rust. It reads and changes the files of a project, runs
commands, and asks before it does anything that is not harmless.

Poney is one agent in the terminal, and a mode for scripts. Sub-agents, a desktop app and a phone
client build on the same engine later.

## Install

You need [Rust](https://rustup.rs). On Windows, rustup also offers to install the Visual C++ build tools that
Rust needs.

```
git clone https://github.com/tymcsky/poney
cd poney
cargo install --path crates/poney-cli --locked
```

Then save an [Anthropic API key](https://platform.claude.com/settings/keys) in the credential store
of your system:

```
poney auth login
```

Poney uses `ANTHROPIC_API_KEY` instead if it is set. Commands that the agent runs do not see the key.

## Use

Run `poney` in a project folder and write what you want.

| Key | |
|---|---|
| Enter | send, also while Poney works |
| Ctrl+J, or `\` before Enter | new line |
| Esc | stop the current work |
| Shift+Tab | switch the mode |
| Ctrl+C twice | leave |

`/tasks` lists the commands that run in the background, such as a development server, and
`/tasks stop 1` ends one. They end when you leave Poney.

`/help` lists the commands, such as `/model`, `/effort`, `/image` and `/commit`.
`poney --continue` goes on with the latest session of the folder, and `poney --resume` lets you
choose one.

`/branch` goes on in a copy of the session, so you can try something and still return to the old one.
`poney --continue --branch` does the same at the start. Both sessions share the project's files.
`/export` writes the session as Markdown into the project, and `poney export <session>` prints it.

If something does not work, `poney doctor` checks the settings, the model, the sandbox and the rest,
without using any tokens.

In scripts, `poney -p` answers one prompt. Nobody can approve anything there, so allow what it needs:

```
git diff | poney -p "Review this change"
poney -p "Fix the failing test" --allow "edit(src/**)" --allow "shell(cargo test *)" --output json
```

The exit code only says whether Poney finished its turn. It is also 0 if the answer says that
something could not be done, so check the result itself.

## Modes

| Mode | Changes to project files | Commands |
|---|---|---|
| `ask` | asks | asks, except for commands that only read |
| `accept-edits` | allowed | asks, except for commands that only read |
| `plan` | blocked until you approve a plan | only commands that only read |

Switch with Shift+Tab or `/mode`, or start with `--mode plan`.

## Undo

Poney saves the project's files before each turn. `/undo` takes back the last turn: its changes to
files, and its messages. `/undo files` leaves the conversation as it is, and `/redo` brings the
files back. An undo returns the whole project to how it was before the turn, so it also takes back
what you changed yourself since then.

Files that `.gitignore` names, repositories inside the project, and everything outside it are not
saved. The copies are in `~/.poney/checkpoints`, apart from your own Git history. You can delete that
folder at any time, and `checkpoints = false` in the settings turns them off.

## Long sessions

When a conversation nearly fills what the model can take, Poney replaces it with a summary that the
model writes, and goes on. `/compact` does this at once. After that, `/undo` can still take back the
files of an older turn, but not its messages.

How early that happens depends on the model: at about 76% of 32K tokens, and at 80% of 200K or 1M.
Poney knows the size of the Claude models, and asks `llama-server` for its `-c` value. For a model
whose size it cannot find out, set it yourself, or Poney only makes a summary once the server
refuses a request:

```toml
context_tokens = 32768
```

## Permissions

Without rules, Poney may read the project, except for files that usually hold secrets, and run a few
commands that only read, such as `git status`. It asks about everything else.

Rules change that. They go into `~/.poney/config.toml`:

```toml
model = "claude-opus-5-6"
effort = "medium"
max_cost_usd = 5.0

[permissions]
allow = ["shell(cargo test *)", "edit(src/**)"]
ask = ["shell(git push *)"]
deny = ["read(secrets/**)", "edit(Cargo.lock)"]
```

- A rule names `read`, `edit`, `shell`, `unsandboxed`, `fetch` or `mcp`, with an optional pattern, or
  `memory`.
  Deny wins over ask, and ask wins over allow.
- Poney can load web pages, and asks once for each site. `fetch(*.rust-lang.org)` allows sites in
  advance. It cannot search the web yet.
- A command is only allowed if every program in it is. Commands with variables, substitutions,
  wildcards or redirections always ask, unless `shell` is allowed as a whole.
- Edits to `.git` and `.poney` always ask.
- A project can have its own `.poney/config.toml`, and a private `.poney/config.local.toml`. Until
  you run `poney trust` in the folder, only their `ask` and `deny` rules count.

## Sandbox

Rules decide whether a command runs. The sandbox limits what it can do then: it can change only
the project and a temporary folder. Inside the project, `.poney` and the files that make Git run
programs (`.git/hooks` and `.git/config`) stay read-only.

| System | Method | Network |
|---|---|---|
| Windows | a restricted token, without administrator rights | **not limited yet** |
| Linux, WSL2 | [bubblewrap](https://github.com/containers/bubblewrap), which you may have to install | off |
| macOS | Seatbelt | off |

`poney sandbox` shows whether it works on your computer, and `poney sandbox -- "command"` tries a
command in it. If there is no sandbox, Poney says so when it starts.

- **On Linux and macOS a command can still read what you can read**, including files that a `read`
  rule denies.
- **On Windows a command can use the network**, so it could send away what it can read. In your own
  user folder that is only the project and the places where development tools are installed. It can
  also create new files where Windows lets every user do that, such as in `C:\ProgramData`.
- A command that needs more, such as `npm install` or `git push`, can ask to run outside the
  sandbox. Only an `unsandboxed` rule allows that in advance, such as `unsandboxed(git push *)`.
- On Windows, Poney adds entries to the permissions of the project and of tool folders such as
  `.cargo`. They belong to identities that only Poney's sandbox uses. The first command in a project
  waits for this.

```toml
[sandbox]
enabled = true
network = false          # true lets commands use the network
write = ["~/.cargo"]     # more folders that commands may change
read = ["~/tools"]       # more folders that commands may read, for Windows
```

## Local models

Poney works with servers that speak the Anthropic API, such as llama.cpp's `llama-server`. Start it
with a model that can call tools:

```
llama-server -m model.gguf --jinja -c 32768
```

Then set it in `~/.poney/config.toml`. Your API key is not sent to it.

```toml
base_url = "http://127.0.0.1:8080"
model = "local"
```

### Other providers

Poney also speaks OpenAI's Chat Completions API, which OpenRouter, LM Studio, Ollama, vLLM and most
other servers have:

```toml
provider = "openai"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"   # the variable with the key, if the server needs one
model = "qwen/qwen3-coder"
```

Without `base_url`, Poney uses OpenAI itself, with the key from `poney auth login --openai` or
`OPENAI_API_KEY`. These settings only work in `~/.poney/config.toml`, because the server sees
everything. Poney only knows the prices of Claude models.

## Instructions

Poney follows `AGENTS.md` and `CLAUDE.md` in the project, in the folders above it up to the top of the
repository, and in `~/.poney`.

## Memory

Poney can note things for later sessions, for example when you correct it or ask it to remember
something. It asks before it saves a note, because a note also counts in every later session. To
allow this in advance, add `memory` to the `allow` rules.

`/memory` shows the notes about the project and where they are. You can edit that file, which is in
`~/.poney/memory`. `memory = false` in the settings turns this off.

## Skills

A skill is a folder with a `SKILL.md` that says how to do something, in the
[Agent Skills](https://agentskills.io/specification) format:

```markdown
---
name: release
description: Makes a release. Use it when someone asks for a new version.
---
Raise the version in Cargo.toml to $ARGUMENTS, then run ./release.sh.
```

The model loads a skill when its description fits the task. You can also start one yourself, such as
with `/release 1.2`. With `disable-model-invocation: true` in the header, only you can.

Poney looks in `.poney/skills`, `.agents/skills` and `.claude/skills`, both in the project and in your
user folder. `/skills` lists what it found.

## MCP servers

[MCP](https://modelcontextprotocol.io) servers give Poney more tools. A server is a program on your
computer or an address:

```toml
[mcp.docs]
command = "npx"
args = ["-y", "@example/docs-server"]

[mcp.tracker]
url = "https://tracker.example.com/mcp"
headers = { Authorization = "Bearer ${TRACKER_TOKEN}" }   # ${...} is an environment variable
tools = ["get_issue", "search"]                           # only these, if you set it
```

- `poney mcp` shows whether they work and what they offer.
- Each new tool asks. `mcp(tracker/get_*)` allows tools in advance.
- The programs run outside the sandbox, with your permissions.
- If the tools need a lot of context, the model looks them up when it needs them.
- A session keeps the tools that it started with, so a new server needs a new session.
- `poney mcp login tracker` signs you in in the browser, for servers that offer this, and
  `poney mcp logout tracker` forgets it. The sign-in is in the system's credential store. If a server
  does not let Poney register itself, set the `client_id` and `callback_port` that you registered
  there.

## Hooks

A hook is a command of yours that runs when something happens:

```toml
[[hooks]]
event = "before_tool"
tools = ["edit_file", "write_file"]     # all tools if you leave this out
command = "python check_freeze.py"
timeout_seconds = 10                    # 60 if you leave this out
```

| Event | When | If the hook ends with exit code 2 |
|---|---|---|
| `session_start` | before the first message | |
| `before_prompt` | before a message goes to the model | the message is held back |
| `before_tool` | before a tool call | the call does not happen |
| `after_tool` | after a tool call | the model sees the reason |
| `needs_approval` | when Poney waits for you | |
| `turn_end` | when the model is done | it goes on, at most three times |

The hook gets a JSON object as its input, with `event`, `cwd`, `mode`, `tool`, `input`, `output` or
`prompt`. What it writes to its error output is the reason. The model also sees the normal output of
`session_start` and `before_prompt`. If a hook fails in another way, Poney only warns you.

Hooks and MCP servers in the settings of a project only start after `poney trust`.

## What leaves your computer

Your messages, and the files and command output that the agent looks at, go to the Anthropic API,
or to the provider or server in your settings. MCP servers get the calls that are meant for them. A site that Poney loads a page from sees the
address of that page.
Sessions and notes are stored unencrypted in `~/.poney`. There is no telemetry.

If a safety check of the model declines a request, the API may answer it with another Claude model.
The default model, Claude Opus 5.6, needs an organization with 30-day data retention.

## Development

```
cargo test    # sandbox tests are skipped if there is no sandbox
cargo clippy --all-targets
```

| Crate | |
|---|---|
| `poney-protocol` | commands and events between the engine and its clients |
| `poney-store` | saved sessions |
| `poney-providers` | model APIs |
| `poney-tools` | files, search, shell, task list and web pages |
| `poney-mcp` | tools from MCP servers |
| `poney-sandbox` | limits for commands, one method per system |
| `poney-engine` | the agent loop, permissions and settings |
| `poney-cli` | the `poney` program |

The tests do not use the network or an API key.
