# Pony

A coding agent for the terminal, written in Rust. It reads and changes the files of a project, runs
commands, and asks before it does anything that is not harmless.

Pony is an agent in the terminal, which can start other agents, a desktop app, an Android app, and a mode for
scripts.

## Install

Take what you need from the [latest release](https://github.com/tymcsky/pony/releases/latest):

| For | File |
|---|---|
| Windows, the desktop app and the terminal | `Pony-…-windows-x64-setup.exe` |
| Windows, only the terminal | `pony-…-windows-x64.zip` |
| Linux, the terminal | `pony-…-linux-x64.tar.gz`, for Ubuntu 22.04, Debian 12 or later |
| Mac with an Apple chip, the terminal | `pony-…-macos-arm64.tar.gz` |
| Android 8 or later | `Pony-…-android.apk`, see [Phone](#phone) |

- **Windows** warns about the files, because they are not signed: choose "More info" and "Run anyway".
  The installer also lets you type `pony` in a terminal. Open a new one after the first installation.
- **On a Mac**, allow the unpacked program once with `xattr -d com.apple.quarantine pony`.
- Unpack the archives, and put `pony` into a folder that is in your `PATH`. On Linux, also install
  `bubblewrap`, which Pony needs for its sandbox.

### From the source

You need [Rust](https://rustup.rs). On Windows, rustup also offers to install the Visual C++ build tools that
Rust needs.

```
git clone https://github.com/tymcsky/pony
cd pony
cargo install --path crates/pony-cli --locked
```

### Choose a model

Pony works with [a model on your own computer](#local-models), or with Claude. For Claude, save an
[Anthropic API key](https://platform.claude.com/settings/keys) in the credential store of your system:

```
pony auth login
```

Pony uses `ANTHROPIC_API_KEY` instead if it is set. Commands that the agent runs do not see the key.

## Use

Run `pony` in a project folder and write what you want.

| Key | |
|---|---|
| Enter | send, also while Pony works |
| Ctrl+J, or `\` before Enter | new line |
| Esc | stop the current work |
| Shift+Tab | switch the mode |
| Ctrl+C twice | leave |

`/tasks` shows what goes on: the steps of the current work and which agent does each of them, the agents
that work, and the commands that run in the background, such as a development server. `/tasks 1` shows
what a command printed, `/tasks stop 1` ends it, and `/tasks stop <name>` ends an agent. Commands end
when you leave Pony. In the app, click on a command to see what it prints. A command that takes longer
than the model wanted to wait, usually two minutes, is not stopped but goes on there.
When a command ends by itself, Pony hears of it and goes on with the work, also if its turn was over. After
you stopped Pony with Esc or undid something, it waits until you write.

`/attach <file>` adds a file to your next message: a picture, a PDF, a text or anything else up to 20 MB.
In the app, use the plus button, paste it, or drop it on the message. Pony puts a copy of it into
`.pony/attachments` in the project, which Git ignores, and removes it after about 30 days. The model
sees short texts at once and reads the others when it needs them. Of a PDF, it gets the text. It also sees
short files of the project at once if your message names them and Pony may read them without asking.

`/btw <question>` asks something on the side, also while Pony works. The answer knows the
conversation, but the work goes on without hearing of it. In the app, Ctrl+; opens this side chat.

The model sees which files your project has, and the content of those that you name. If the whole project has at most
8 files with 6,000 bytes together, it sees all of them at the start.

If your request is about tests that fail, or begins with a command for tests, such as "Run `npm test`", Pony runs
them before the model says anything, if that needs no permission from you.

If tests of a project in JavaScript, TypeScript, Python, Ruby, PHP or Go fail after a change, Pony runs them once
more on a copy of the files as they were before your request, and tells the model which of them failed there too. It
leaves this out if it takes longer than a minute, or if it would need a permission from you.

If tests in JavaScript, TypeScript or Python fail, Pony also runs them once more, step by step, and shows the model
which lines ran and which values they read. A small model otherwise works that out in its head, and is often wrong.
Pony uses the debugger that is part of Node and Python, so nothing in your project changes. It does this again only
after the code changed, for 30 seconds at most, and only if the tests need no permission from you.

If code changed and the tests of the project did not run after that, Pony runs them itself before the end, if
that needs no permission from you, and sends the model back if they fail. Otherwise it asks the model once to run
them. It also sends the model back if tests failed and the answer does not say so. This works for projects in JavaScript,
TypeScript, Python, Rust and Go whose tests Pony can find. It also sends the model back once if one of its
changes left a syntax error, an import that leads nowhere, a name that the file needs and does not have, or code
that can never do what it says (such as `x === NaN`), and once if code that it wrote into a new file is still in the old one, or if a file that you named is still not there. If an
import names the wrong file, only one file of the project has the name, and the model just made that file or
gets the import wrong a second time, Pony corrects it by itself. It adds a missing import in the same way,
and corrects one that starts from the wrong folder. It also puts back brackets and other signs that
the model lost in code copied from another file, if the new file is broken without them, and lets tests use what
Node has if the project has no Jest. You see all of this in the diff. After a change that renames or removes a function, Pony tells the model which
lines of the project still use the old name. Pony can also rename something in all files of the project
with one call, or move functions to another file and correct the imports. You see a diff of each file.

While the model works on a project in Rust, Go or TypeScript, Pony runs the compiler in the background after each
change (`cargo check`, `go vet`, or the project's own `tsc`). The model hears about new errors with its next step,
also about those in files that it did not open, and it cannot end without a word about them. This only happens
if the model could run the command without asking you.

If your request has examples with plain values, such as `slug("A b")` has to give `"a-b"`, Pony calls the function
at the start and after each change, and tells the model what it really gives. This is for JavaScript, TypeScript and Python, and only
happens if the model could run the command without asking you. For the
first one that is wrong, it also shows the lines that ran and the values in them. If an example has an
option, as `price(5, "de")` does, Pony also tries `price(5, "en")` before and after the change, and tells the model if
its change reached further than your request.

Before Pony ends work that changed files, it compares the result with your whole request and with the rules in
`AGENTS.md` and `CLAUDE.md`, in a request to the model that does not know the conversation. This request also
shows all that changed in the files, so that the model can find mistakes in its own code. If something is
missing or wrong, or if nothing shows that it works, you see a list of these points and Pony goes on with
them. After the second time it stops and says what is still open. It compares also each time that a task list
is finished. Small changes are not checked.

If you ask Pony to keep going until you say stop, it begins the next round by itself after each one. A
small request in between, or pressing stop, does not end that. It ends when you say so, when a round
changes nothing, or after 50 rounds without a message from you. `finish_check = false` in the settings
turns all of this off, the compiler in the background and the examples too.

A small model writes code well enough, but it plans badly and overlooks its own mistakes. `advisor` names a
stronger model that helps it at a few moments, while the model of the session still does all the work:

- when the model has looked around and written its task list, the advisor says how to do the work
- when it goes in circles, the advisor says what it probably got wrong
- before the work ends, the advisor makes the comparison above

That is a handful of requests, so a model in the cloud costs little here:

```toml
advisor = "cloud"     # a table [models.cloud], or a name that the main server knows
```

The server of that model then gets your messages, the work on them and what changed in the files. If it
does not answer, the model of the session goes on alone, and Pony tells you so.

When Pony is done, it suggests what you could write next. Tab or the right arrow puts that into the prompt box, and in
the app a click does too. If Pony came across other work, such as a bug in another place, it lists that
below its answer. **Do it here** in the app, or `/follow-up 1` in the terminal, lets Pony go on with it in the
same session. **New session**, or `/follow-up 1 new`, gives it one of its own. Both come from one short request to the model of the session, which knows the conversation already. A local
model only gets this request while nothing else needs it, and Pony ends it as soon as you or another
session do. `suggestions = false` in the settings turns it off.

`/help` shows the most useful commands, and `/help all` every one, such as `/model`, `/effort`, `/attach` and
`/commit`. `/init` writes an `AGENTS.md` for the project, and `/review crates/parser` looks for bugs
there without changing anything. In the app, what it finds is a list that you go through: let Pony fix
a finding, dismiss it, or ask about it.
`pony --continue` goes on with the latest session of the folder, and `pony --resume` lets you
choose one.

`/branch` goes on in a copy of the session, so you can try something and still return to the old one.
`pony --continue --branch` does the same at the start. Both sessions share the project's files.

To let several sessions work on one project at the same time, give each its own copy of it: start
with `pony --copy`, or choose **Own copy** in the app before the first message. Such a copy is a Git
worktree on a branch of its own, `pony/...`, with your files as they are now, also those that are not
committed. Nothing changes in the project until you bring the work in with `/merge`, or with **Bring
into the project** in the app. If the project changed in the same places meanwhile, Pony puts both
together in the copy first, and asks you if only one of the two can stay. Files that `.gitignore` names are missing in a copy. List those that it
needs, such as `.env`, in a file `.worktreeinclude` in the project, in the form of a `.gitignore`.
The copies are in `~/.pony-worktrees`. Pony removes one when you archive its session in the app, or
leave the terminal, if the project has all its changes.

`/export` writes the session as Markdown into the project, and `pony export <session>` prints it.

If something does not work, `pony doctor` checks the settings, the model, the sandbox and the rest,
without using any tokens. `pony --version` names the build, and the app shows it in the settings. The
last number is how many commits it has, so a newer build has a higher one.

In scripts, `pony -p` answers one prompt. Nobody can approve anything there, so allow what it needs:

```
git diff | pony -p "Review this change"
pony -p "Fix the failing test" --allow "edit(src/**)" --allow "shell(cargo test *)" --output json
```

The exit code only says whether Pony finished its turn. It is also 0 if the answer says that
something could not be done, so check the result itself.

## Modes

| Mode | Changes to project files | Commands |
|---|---|---|
| `ask` | asks | asks, except for commands that only read |
| `accept-edits` | allowed | allowed if the sandbox keeps them in the project, otherwise as in `ask` |
| `auto` | allowed | the model checks them, and refuses harmful ones without asking you |
| `plan` | blocked until you approve a plan | only commands that only read |

Switch with Shift+Tab or `/mode`, or start with `--mode plan`. In the app, a new session starts in
the mode that you chose last for one, unless its project has its own.

The sandbox keeps commands in the project on Windows after `pony sandbox --setup`, as long as the
settings open no `hosts`, `network` or `write` folders. Then `accept-edits` runs builds, tests and
scripts without asking. It still asks before a command that leaves the sandbox for more
than reading, uses Git for more
than looking, or names `.git`, `.pony` (apart from logs in it) or a file that usually holds secrets. `/undo` takes back what
commands change in the project, except for files that Git ignores. To be asked about every command,
add the rule `ask = ["shell"]`.

In `accept-edits` and `auto`, Pony also deletes a file in the project without asking if it made that file
itself in this session and nobody else has changed it since, such as a test script. In `auto`, PowerShell
commands that only list the names of files can look anywhere on the computer, except in `.pony` and
where a rule is against it. What is in files outside the project still asks. The temporary folder that the
sandbox gives a session can be read in every mode, and in these two modes Pony can also write there without
asking, for example a script for a try. Commands can do that anyway, and the folder is deleted with the session.

In `auto` mode, everything that would ask in `accept-edits` goes to a model first, which sees only what
you wrote, that one call and the names of the files that Pony itself made, not the files or pages that it read. Routine steps then run, such as
building, testing, or installing the project's packages. On Linux and macOS, a command runs without this check
if the sandbox keeps it from changing or sending anything outside the project, and it names no file there. Pony never asks you for permission in this mode. It
refuses a call that deletes something for good, pushes, publishes, changes something outside the project,
could send data away, or is not what you asked for, and also if the check gives no clear answer twice. The
agent then goes on without it, and says in its answer what it left out. If you tell it to do that after all, the
check takes this into account. A command that it does not let out of the sandbox runs inside instead, if it would be
allowed there. What only you may allow is refused without a check: calls that one of your `ask`
rules names, and access to files that usually hold secrets, `.git` and `.pony`. For those, choose another mode. The
[project's folders](#projects) for downloaded tools and artifacts are open to the agent, and so is what programs
printed: `.pony/output` in the project, and `.txt` and `.log` files directly in its `.pony`. Pony still passes
on a question that the agent has for you, and asks at a cost limit. The check is a model and can be wrong, so
keep the sandbox on, and use `ask` for work where a mistake would be bad. Each check is one more short
request. On a local server it takes the place of a conversation for a moment, so give the server
[room for the others](#how-many-conversations-a-local-server-keeps). `auto.model` lets a smaller model do it, and `auto.notes` tells it what you find normal:

```toml
[auto]
model = "small"
notes = ["Pushing to branches of my own repositories is fine"]
```

## Agents

Pony can give a part of the work to another agent, for example to search a large project, or to look
into three things at the same time. Such an agent has a conversation of its own and returns only its
answer, so the main conversation stays small. The model decides by
itself when that helps. You can also ask for it ("use agents to review each crate").

- An agent either only reads, or can also change files. Each one that changes files works in its own
  copy of the project, so several can do so at the same time.
- An agent never may do more than the main one. If it needs your approval, the question names it. In `auto` it never does.
- `/agents` lists them, `/agents stop <name>` ends the work of one, and `/agents tell <name> <message>`
  tells it something. If you write a message while Pony waits for its agents, it answers you first.
- Pony gets each answer as soon as it is there. If another agent needs something from it, Pony tells
  that agent, also while it works.
- `/coordinate <goal>` lets Pony split a larger goal into parts, give each one to an agent, and check
  the results.
- What agents use counts towards `max_cost_usd`.

A copy has the project's files as they are now, but not what `.gitignore` names, so a first build
there starts from nothing. When the agent is done, Pony merges its changes into the project. In
`ask` mode it shows you all of them at once and asks. If others changed the same lines in the
meantime, the agent puts both together first. If you decline, or the agent fails, its changes stay
in the copy, and it can go on with them.

The copies are in `~/.pony-worktrees`. In a Git repository, each one is a worktree with the same
history, but without a branch. Pony removes a copy at the end of the session if the project has all
its changes, or else after 30 days. If no copy can be made, agents that change files take turns.

A local server usually works on one request at a time. Pony asks `llama-server` how many it takes,
and lets no more agents work at the same time. The others wait. The main conversation goes first. While one agent runs a
longer command, such as a build, another one uses the model.

```toml
parallel_requests = 2    # if your server takes more at once, and Pony cannot find that out

[agents]
enabled = true
max_running = 4          # how many work at the same time, if the server takes that many requests
copies = true            # false lets those that change files take turns in the project itself
```

Some models should have their server to themselves, for example a local one with a single
conversation and all of the context. Turn sub-agents off for such a model, with "Work with sub-agents"
in its settings in the app, or here:

```toml
[models.big]
sub_agents = false
```

- Pony then starts no agents with that model, and none next to it on the same server.
- If `[agents]` names a model on another server, that one still works for it.
- Other models keep their agents. If you change the model in the middle of a session, the new one counts
  from then on. Agents that already work finish first.
- A name without a table, such as `local`, stands for the model that the main server has loaded.
  `llama-server` says which one that is.
- `enabled = false` in `[agents]` turns agents off for all models, whatever their own setting says.

You can describe agents of your own in `.pony/agents/<name>.md`, in the project or in your user
folder. Files in `.claude/agents` work too. The model then finds them as further kinds of agents:

```markdown
---
name: reviewer
description: Reviews a change before it is committed
tools: read_file, grep, glob
---
Look for mistakes in the logic and for missing tests. Name the file and line of each one.
```

Without `tools` it has all of them. It gets no copy of the project if none of its tools can change
anything.

Agents use the model of the session. `model` in such a file, or in `[agents]` for all of them,
gives them another one:

```toml
[agents]
model = "cloud"
effort = "low"                       # if they should work less hard than the session

[models.cloud]                       # on a server of its own, next to the main one
provider = "openai"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"
model = "qwen/qwen3-coder"
```

Such an agent sends what it reads to that server. The server of a model can only be set in
`~/.pony/config.toml`, and the files of a project can only choose a model if you trust the project.
With `provider = "anthropic"` and no `base_url`, the model is on Anthropic's own server. The names
`opus`, `sonnet` and `haiku` stand for the latest Claude models if Anthropic is your main server. On
another one they are ignored, unless you have a table such as `[models.sonnet]`. You can also switch
the session itself with `/model cloud`.

## Projects

A project is a folder with its own instructions, files and defaults. Pony makes one for each folder when you
start the first session there, with the name of the folder, and you add the rest whenever you want. In the app,
choose **Projects** above the sessions, or the name of a project in the list. In the terminal:

```
pony project new "Trail map" --instructions "Use meters. The app has to work offline."
pony project add "Trail map" brief.md   # a file that all its sessions can read
pony project                            # all projects
pony project delete "Trail map"
```

- Each new session of a project starts with its instructions, and with a list of its files. The model,
  the effort, the mode and whether the session gets its own copy are set there too. In the terminal, a new session
  belongs to the project of the current folder, or to the one after `--project`.
- The first project that you make for a folder takes the place of the one that Pony made there, with its sessions.
  A folder can have more of them. New sessions then belong to the oldest one, unless you choose another.
- When Pony makes something worth keeping, such as a plan or a report, it saves that as an artifact of
  the project. Later sessions can read it, and you name one with `@release-plan.md` in a message.
- What Pony downloads for a project, such as a compiler or a game engine, goes into its `tools` folder and stays
  there. Every session and agent of the project is told which programs and files are there, and open sessions
  hear about new ones, so nothing has to be downloaded or searched for again. Commands find the folder as
  `PONY_TOOLS`. Pony never empties it, so delete there what you no longer need.
- The app groups sessions by project, and you can move a session into another one. The list shows the latest five of each, and those that work or
  need you. The arrow beside a name folds its sessions away. A session that you move gets the instructions with its next
  message.
- Deleting a project removes its instructions and all files in it for good. The folder that you work in is not
  touched. The sessions go to the archive, and its scheduled tasks pause. A new session in the folder makes a new
  project.

Everything is in `~/.pony/projects`. A phone can start sessions in a project and read its files, but not
change it.

## Scheduled tasks

A task starts a new session at set times, such as a look at the project each morning. In the app, choose
**Scheduled** above the sessions. In the terminal:

```
pony schedule add weekdays 09:00 "Look for outdated packages, and say which updates are safe"
pony schedule add --mode auto --copy every 12h "Run the tests, and fix what fails"
pony schedule                 # the tasks, when they run next, and how the last run went
pony schedule run 1           # now, in addition to its times
pony schedule open 1          # goes on with its last session here
pony schedule pause 1         # or resume, or remove
```

The time can be `daily 09:00`, `weekdays 09:00`, `mon,thu 09:00`, `every 2h`, `tomorrow 09:00` or
`2026-12-24 09:00`. In a session, `/schedule daily 09:00 <prompt>` does the same.

- **A task does not start a local model.** If its model does not run, for example because you need the
  graphics card for something else, the task waits, and runs once you have started the model yourself.
  `--start-model` lets a task start it. Even then it never replaces another model that runs.
- What was missed, because the computer was off or the model did not run, is made up for by one run, up
  to a week later. A task does not start again while its last run still works or needs your answer.
- Nobody may be there to answer questions, so choose a mode that fits. In `ask`, the session waits for you
  at the first command that needs approval.
- The background process runs the tasks, so the computer has to be on and
  [awake](#keep-the-computer-awake), and you have to be signed in. With tasks, the app lets Pony start when you sign in. If you only use the terminal, start `pony`
  once after a restart.
- Pony keeps the last 20 runs of a task in the list, and archives the sessions of older ones.

## Desktop app

The app shows the sessions of all your projects in one window, with the changes, a terminal, a
preview of your dev server and the project's files beside the chat. There is an installer for Windows in the
[latest release](https://github.com/tymcsky/pony/releases/latest). The app and the terminal use the same
`pony`, settings and sessions, so an installation updates both. If you have another copy of `pony`, such as
from `cargo install`, a new terminal finds the one of the app first.

In a folder without Git, the changes are the edits of the session. Each file is listed once, with all that
changed in it.

Files also open in your own editor: with the button above a file, the one beside each changed file, a
right click, or Ctrl+click on a file name or a line. Pony finds the usual editors, such as VS Code,
Cursor, Zed, Notepad++ and those of JetBrains, and most of them go to the right line. The arrow beside
the button and the settings let you choose one, or any other program.

Ctrl+/ shows the keyboard shortcuts. [apps/desktop](apps/desktop) says how to build it.

## Pull requests

If the project is on GitHub, Pony shows the pull request of the branch with its checks: in the app under
"Pull request" beside the chat and above the changes, in the terminal with `/pr` and in the last line. This needs
the [GitHub CLI](https://cli.github.com), signed in with `gh auth login`.

| In the app | In the terminal | |
|---|---|---|
| Open a pull request | `/pr open` | the agent commits, pushes and writes the text |
| Fix problems and push | `/pr fix` | failed checks, review comments and conflicts |
| Merge when ready | `/pr merge` | merges once all checks have passed and nothing else is missing |

- **Fixes.** Once all checks are done, the agent gets the logs of the failed ones, and works on them in the session
  with its permissions. In `ask` mode it waits for you at each change, so `accept-edits` or `auto` fit better.
  Pony then commits and pushes to the branch of the pull request itself, without running Git hooks, and never
  with force. If the branch lacks the latest state of the other one, Pony merges that in.
- **When Pony does not start or push.** It only starts a fix if everything is committed and pushed. It pushes nothing
  if you asked for something else in the same turn, if the turn was stopped, if conflicts are left, or if a file
  looks like it holds secrets. After three tries without success it stops.
- **Comments** only count if they are from people with access to the repository. The agent never sees others.
- **Merging** waits for running checks, asked changes and the rules of the repository. It only merges the
  commit that you have here too. It uses a merge commit if the repository allows that, or else a squash.
  A pull request without any checks is ready after about a minute.
- Both only go on while the session is open in the terminal, or while Pony's background process runs. They end
  with the merge, and when you archive the session.

## Phone

The Android app shows the sessions of your computer. You can start one in a folder that already has a
session, read along, answer, allow or refuse what the agent asks, stop it, and look at the changes and
files. It tells you when an agent needs you or is done. Its settings also start and stop the
[local models](#local-models) that you have set up on the computer. All work stays on the computer, which
has to be on and [awake](#keep-the-computer-awake).

1. Install the APK from the [latest release](https://github.com/tymcsky/pony/releases/latest) on the phone, or
   build it as [apps/android](apps/android) says.
2. On the computer, choose Phone in the settings of the desktop app, or run `pony phone on`.
3. Scan the code there with the phone, or the one that `pony phone pair` shows. It works once, for five
   minutes.

`pony phone` lists the phones, `pony phone remove <name>` locks one out, and `pony phone off` ends the
access. While it is on, the background process keeps running, and the desktop app starts it when you
sign in to the computer.

The phone and the computer find each other with [iroh](https://www.iroh.computer), without an account
or an open port. They talk directly if they can. If the network does not allow that, a public relay of
iroh's makers passes the data on. It is encrypted between the two devices, so a relay sees their
addresses and the times, but not the content. `PONY_RELAY` names a relay of your own.

A phone can do nothing else on the computer: it cannot change settings, add models, trust a project,
open a terminal, edit files or pair another phone. But what it asks the agent to do runs with the
permissions of that session, so treat a paired phone like a key.

To save the battery, the app is only connected while you look at it or while an agent works, for up to
an hour. Otherwise it looks about every 15 minutes, so news about work that began at the computer can be
that late.

### Keep the computer awake

A computer that sleeps cannot be reached from the phone, and runs no scheduled tasks. Turn on **Keep this
computer awake** under Phone in the settings of the desktop app, and it does not fall asleep by itself while
the app is open, also minimized. The screen can still turn off. It is off until you turn it on, and the app
remembers it. When you close the app, the computer sleeps as usual.

The computer still sleeps if you choose that yourself or close a laptop. On battery, Windows can also end it
after a while. On Linux it needs systemd, which may then also refuse when you choose to sleep.

## Settings

Everything is in `~/.pony/config.toml`. You can change it in three ways, which all keep your comments:

- **In the desktop app**, with the gear or Ctrl+,. An idle session that is open uses the new settings
  as soon as you close them, and one that works uses them afterwards.
  **Models** says which model the main agent, the sub-agents and the checks of `auto` mode use.
- **In the terminal**, with `pony config`, or `/config` in a session:

  ```
  pony config keys                                   # every setting, and what it means
  pony config set model big                          # the main agent
  pony config set agents.model small                 # the sub-agents
  pony config set agents.max_running 2               # how many of them work at once
  pony config add permissions.allow "shell(cargo test *)"
  pony config unset agents.max_running               # back to the default
  ```

  `pony models` and `pony mcp` have commands of their own to add, remove and switch things.
- **In an editor.** Pony says so if the file has a mistake.

## Background process

`pony daemon` is for the desktop app. This process holds the sessions, so that their work goes on
when a window closes, and several windows can show the same one. An app starts it when it needs it.
It ends 15 minutes after the last app has left and all work is done, unless phones may connect or tasks are scheduled.

`pony daemon status` lists what it holds, and `pony daemon stop` ends it with everything it works
on. The sessions stay saved. The process sees the environment variables from when it was started, so
stop it after you change one, such as an API key.

Only your own user can connect to it, and commands in the sandbox cannot. `pony` in the terminal
does not use it yet. A session is open in one of the two at a time.

## Undo

Pony saves the project's files before each turn. `/undo` takes back the last turn: its changes to
files, and its messages. `/undo files` leaves the conversation as it is, and `/redo` brings the
files back. An undo returns the whole project to how it was before the turn, so it also takes back
what you changed yourself since then.

You can also go back to any of your messages, and take back the files, the chat, or both. In the
app, point at the message and choose the arrow beside it, or type `/rewind` for a list. In the
terminal, `/rewind` lists your messages with numbers. `/rewind 3` goes back to before the third one,
`/rewind 3 files` changes only the files, and `/rewind 3 chat` only the conversation. Pony puts the
message back into the prompt box, so that you can change it. `/redo` brings files back, but not the
chat. To keep the chat as it is, make a copy with `/branch` first.

Files that `.gitignore` names, repositories inside the project, and everything outside it are not
saved. The copies are in `~/.pony/checkpoints`, apart from your own Git history. You can delete that
folder at any time, and `checkpoints = false` in the settings turns them off.

## Long sessions

When a conversation nearly fills what the model can take, Pony first drops old results of tools, such
as the output of commands and files that the model read long ago. The files that it read last stay if
there is room for them. With `llama-server`, most of what the model thought in older steps can go too. If
that is not enough, it replaces the conversation with a summary that the model writes, and goes on. The
last steps stay beside it, with long parts shortened. `/compact` does this at once. Going back to a
message from before the summary brings the whole conversation from that time back.

How early that happens depends on the model: at about 76% of 32K tokens, and at 80% of 200K or 1M.
Pony knows the size of the Claude models, and asks `llama-server` for its `-c` value. For a model
whose size it cannot find out, set it yourself, or Pony only makes a summary once the server
refuses a request:

```toml
context_tokens = 32768
```

`/context` shows what fills the conversation, such as files that Pony read, the output of commands and
the descriptions of tools. In the app, click on the percentage below the message. A summary at once is there too. The server only counts
all tokens together, so the parts are estimates.

When a command or an MCP tool prints more than the model gets at once, Pony puts the whole output into
`.pony/output` in the project, where the model can search it. Git ignores that folder, and Pony removes
an output after about 30 days.

A model with little room gets long files and results in smaller parts, and at up to 100K tokens one
reply can take a quarter of the room at most.

Models can get stuck in a loop, above all small ones. Pony notices that in three ways:

- **Calls:** if a model repeats calls that bring nothing new, Pony tells it so. When six of the
  last twelve replies did only that, it starts again with a summary and is told to try another way. The
  second time, the turn ends.
- **Thoughts:** if a model goes over the same thoughts again and again, also in other words, Pony stops the
  reply and tells the model to decide. After three tries it also starts again with a summary, once.
- **Text:** Pony also stops a reply that only repeats the same text, and tries again.

If a model stops before it is done, Pony sends it on, unless it asked you something. After six changes to
code without running anything, Pony reminds it to try them. If the same command fails three times although the
model changed something before each run, Pony tells it to look for another cause before the next change.

## Settings for a model

A table for each model sets how it works. The table has the model's name, or any other name with
`model` in it:

```toml
[models.local]
effort = "low"
context_tokens = 49152
max_output_tokens = 12288
max_thinking_tokens = 2048   # with llama-server, which then ends the thoughts of the model
temperature = 0.6
top_p = 0.95
top_k = 40
min_p = 0.05                 # llama-server only
images = false               # whether the model can see pictures, if Pony gets it wrong
```

What is not set is left to the server. A model with up to 100K tokens on llama-server may think for a
24th of its room, unless you set something else. Then it has to act.

`repeat_penalty` and `presence_penalty` also only go to llama-server.

## Permissions

Without rules, Pony may read the project, except for files that usually hold secrets, and run a few
commands that only read, such as `git status`. It asks about everything else.

Rules change that. They go into `~/.pony/config.toml`:

```toml
model = "claude-opus-5-6"
effort = "medium"
max_cost_usd = 5.0           # for a session
max_cost_per_day_usd = 20.0  # for all sessions of a day

[permissions]
allow = ["shell(cargo test *)", "edit(src/**)"]
ask = ["shell(git push *)"]
deny = ["read(secrets/**)", "edit(Cargo.lock)"]
```

At a cost limit Pony pauses and asks whether it may go on. In scripts it stops there. Models whose
price Pony does not know, such as local ones, do not count.

- A call that an `ask` rule names is refused in `auto`, because that mode does not ask.
- A rule names `read`, `edit`, `shell`, `unsandboxed`, `fetch` or `mcp`, with an optional pattern, or
  `memory`.
  Deny wins over ask, and ask wins over allow.
- Pony can load web pages, and asks once for each site. `fetch(*.rust-lang.org)` allows sites in
  advance.
- A command is only allowed if every program in it is. Commands with variables, substitutions,
  wildcards or redirections always ask, unless `shell` is allowed as a whole. Only `~` and `$HOME` are
  fine in a command that just reads.
- In PowerShell, pipelines that only read run without asking, such as
  `Get-ChildItem -Recurse | Where-Object { $_.Length -gt 1MB }`. Pony looks inside the script blocks,
  and asks if a command could reach files outside the project or files that usually hold secrets.
- Agents may list and read the files of their own Pony project without asking, also as
  `~/.pony/projects/...` or `$env:USERPROFILE\.pony\projects\...`. Everything else in `~/.pony` asks.
- Edits to `.git` and `.pony` always ask, and `auto` refuses them. Only the project's artifacts change like
  the files of the project, and in `auto` the check decides about its downloaded tools.
- A project can have its own `.pony/config.toml`, and a private `.pony/config.local.toml`. Until
  you run `pony trust` in the folder, only their `ask` and `deny` rules count.

## Web search

The model can search the web through [Tavily](https://tavily.com), which works without a key up to a
limit. Pony asks before the first search of a session, because the query leaves your computer. Allow
it for good with the rule `fetch(api.tavily.com)`.

You can add a key, choose another service, or turn searches off, but only in your own
`~/.pony/config.toml`:

```toml
[search]
service = "searxng"            # or "tavily", "brave", "off"
url = "http://127.0.0.1:8888"  # only for a server of your own, with json among its search formats
key_env = "SEARCH_KEY"         # the environment variable with your key; brave needs one
```

Pony can also start [SearXNG](https://docs.searxng.org) for you, or another server with the same API:

```toml
[search]
url = "http://127.0.0.1:8888"

[search.server]
program = "/home/me/searxng/venv/bin/python"  # must keep running, and not go to the background
args = ["-m", "searx.webapp"]
env = { SEARXNG_SETTINGS_PATH = "/home/me/searxng/settings.yml" }
```

It starts without a window when the app opens, and it is then the default for searches. When the app is
closed and no session works any more, it stops. If a server runs at that address already, Pony uses it
and never stops it. What the server prints is in `~/.pony/search/search.log`.

If your server fails, searches go to Tavily for two minutes. Pony asks before the first one, like for any
other site.

Pony searches before it builds on a guess: when you name something real that the result should be like,
when it is not sure how a function or a file format works, or when you say that something is still not
right. If an error comes back after two changes and nothing was looked up, Pony reminds the model to do it.

Of a long page, the model can ask for only the parts that fit what it needs, so that the rest does not
fill the conversation. When a long conversation is summarized, the summary keeps the facts that were found,
with their links.

If a service refuses a search, Pony looks things up on the official site or on GitHub instead.

When a download from a GitHub release is not found, Pony asks `api.github.com` for the files that the
release really has, and shows them to the model. It does this only for commands that can reach GitHub
themselves. If a site sends an error page instead of the file, the command counts as failed.

## Opening what it builds

Pony opens what it has made and uses it before it says that it is done. It gets back what is on the
screen, the errors, and what changed after each click and key.

| What | How |
|---|---|
| Web pages, from a file or a development server | in Chrome, Edge, Chromium or Brave, without a window and without your profile |
| Programs in a terminal | in a terminal of their own |
| Windows programs with a window | on your screen, in the background as far as the program allows |

Some Windows programs draw nothing while the monitors are off, so Pony would only see an old or empty
picture. If they are off, Pony switches them on when it opens or looks at a window. They stay on until
Windows switches them off again.

- A page can use this computer and the usual sites for libraries, such as jsDelivr, unpkg and Google
  Fonts. Everything else is blocked. Pony asks before it opens another site.
- A Windows program runs outside the sandbox, so Pony asks first. The same is true for a program in a
  terminal on Windows.
- Some Windows programs ignore steps from the background, such as drawing programs and many games. Pony
  then brings the program to the front and uses your mouse and keyboard for a moment. It waits until you
  have not touched them for a second, only acts in windows of that program, and gives you back your pointer
  and your window afterwards.
- Pony never uses a program that was open before, because that one is yours.
- The model can enlarge a part of the picture with the points written on it, to read something small or to
  click where a program does not say what it shows. After a click that changes nothing, Pony shows it the
  surroundings of that click.
- On Windows, a command in the sandbox can neither see your screen nor click on it. Pony says so to the
  model at once, instead of asking you about a command that cannot work.
- 3D pages are drawn by the processor, so they run slower than in your own browser.
- A model that can see gets a picture. The others get it in words: its colours, where something is
  drawn, and how much of it changed. Pony asks the server whether the model can see. If it is wrong,
  set `images = true` or `images = false` in the table of the model.

`pony doctor` shows which browser is used. To choose another one, set `PONY_BROWSER` to its path.

## Sandbox

Rules decide whether a command runs. The sandbox limits what it can do then: it can change only
the project, the project's folder for downloaded tools and a temporary folder of the session. Inside the project, `.pony` and the files that make Git run
programs (`.git/hooks` and `.git/config`) stay read-only. Pony does not ask you about
deleting something in `.pony` from inside the sandbox, because that cannot work.

| System | Method | Network |
|---|---|---|
| Windows | a restricted token, and a Windows user for each project after the setup | off after `pony sandbox --setup` |
| Linux, WSL2 | [bubblewrap](https://github.com/containers/bubblewrap), which you may have to install | off |
| macOS | Seatbelt | off |

`pony sandbox` shows whether it works on your computer, and `pony sandbox -- "command"` tries a
command in it. If there is no sandbox, Pony says so when it starts.

- **On Linux and macOS a command can still read what you can read**, including files that a `read`
  rule denies.
- **On Windows a command can use the network until you run the setup below**, so it could send away
  what it can read. In your own user folder that is only the project and the places where
  development tools are installed. It can also create new files where Windows lets every user do
  that, such as in `C:\ProgramData`.
- A command that needs more, such as `npm install` or `git push`, can ask to run outside the
  sandbox. Only an `unsandboxed` rule allows that in advance, such as `unsandboxed(git push *)`.
- Programs in the sandbox cannot use your accounts on Windows, or while the network is off. So Pony runs
  `gh` only outside it. If nobody is signed in, Pony starts the sign-in and gives you a code, which you
  confirm in your browser.
- Commands outside the sandbox get the same two folders, so that a tool that one of them downloads can
  be used inside. Pony deletes the temporary folder when the session is closed, and keeps the
  [tools](#projects). Commands in the sandbox can change what is in both, as they can in the project.
  Think of that before you allow a command that runs something from there.
- On Windows, programs in the sandbox find an empty folder of the session in place of `AppData`, so
  they can save settings, but do not see your own. Installed tools such as those of npm are linked
  in it. A few programs ask Windows for the folder instead of reading `APPDATA`. They still cannot
  save there.
- On Windows, curl, PowerShell and Cargo cannot open secure connections in the sandbox, because Windows
  does not offer its own encryption there. Pony tells the model to run such a download outside, which
  asks you first. Git, Node.js, npm and Python work.
- On Windows, some programs cannot read the output of programs that they start until you run the setup
  below. Node.js is one of them, so `npm test` and many build tools stop with `spawn EPERM`.
- On Windows, Pony adds entries to the permissions of the project and of tool folders such as
  `.cargo`. They belong to identities that only Pony's sandbox uses. The first command in a project
  waits for this.

```toml
[sandbox]
enabled = true
network = false          # true lets commands use the network
hosts = ["github.com"]   # hosts that commands may still reach, for Windows
write = ["~/.cargo"]     # more folders that commands may change
read = ["~/tools"]       # more folders that commands may read, for Windows
```

### Blocking the network on Windows

```
pony sandbox --setup
```

This shows what it changes and asks before it starts. Windows then asks for the approval of an
administrator, which has to be the user who runs Pony. It is needed once.

- It adds 17 Windows users and a group, all named `pony-` and eight characters, and hides them from the
  sign-in screen. Commands run as these users, and firewall rules named "Pony sandbox" keep them off the
  network. Nobody else is affected.
- Each project gets one of the users for itself, so that its programs can work with each other while
  other projects stay closed. When a project is deleted, its user is free again. More than 16
  projects share the last user. There, Node.js cannot read the output of other programs.
- If you ran the setup with an older Pony, run it again to get these users. `pony sandbox` tells you.
- Pony tests the block each time it starts. If it does not work, `pony doctor` and `/sandbox` say
  why.
- Commands can still connect to programs on your computer at port 49152 and above, which Windows
  hands out by itself, so tests that start a server work. Lower ports, such as those of databases
  and development servers, are blocked. You can open a server that a command started in your browser.
- Git sees that a repository which a command created belongs to another user. Run the command that
  Git suggests if you want to use it yourself.

`pony sandbox --remove` undoes all of it.

**One gap stays.** Windows looks up names in a service that everyone shares, and rules cannot tell
for whom it asks. A command could hide a little data in the name of a site and have Windows look it
up. Web requests, other connections, ping and file shares are blocked.

`hosts` lets commands reach some sites anyway, through a proxy that Pony runs. `*.github.com` stands
for all names below `github.com`, but not for `github.com` itself. Git, Node.js, npm and Python can
use it. Cargo, curl and PowerShell cannot open secure connections in the sandbox, because Windows
does not offer its own encryption there, so `cargo fetch` still has to run outside it. A command can
also send data to an allowed site, so think twice about sites where anyone can upload something.

## Local models

Pony works with any model that can call tools, and with any server that has the API of Anthropic or
OpenAI. This is llama.cpp's `llama-server`, which `winget install llama.cpp` installs on Windows and
`brew install llama.cpp` on macOS and Linux:

```
llama-server -m model.gguf --jinja -c 32768
```

Then set it in `~/.pony/config.toml`. Your API key is not sent to it.

```toml
base_url = "http://127.0.0.1:8080"
model = "local"
```

Pony can also start the server for you, and switch between models that do not fit into the graphics
memory together. Give it the command, or the script that you use now:

```
pony models add big --script C:\llama\start-big.cmd
pony models add small -- llama-server -m small.gguf --jinja -c 65536 --parallel 2
pony models start small       # stops the model that has the same address
pony models use small         # for new sessions
pony models                   # what runs
```

The command can be for any server. Pony knows the port, the API and the way to stop of llama-server,
Ollama, LM Studio, vLLM, SGLang, KoboldCpp, MLX, LocalAI and containers of them. For another one, it
takes the port from `--port`:

```
pony models add qwen -- ollama run qwen3:14b
pony models add studio -- lms server start
pony models add big -- "source venv/bin/activate && vllm serve Qwen/Qwen3-8B --port 8000"
pony models add boxed -- docker run --gpus all -p 8000:8000 vllm/vllm-openai --model Qwen/Qwen3-8B
```

A server such as Ollama has many models at one address. They run together, and if Ollama runs already,
Pony uses it as it is. Its default context of 4096 tokens on most cards is too small for an agent, so
Pony starts it with `OLLAMA_CONTEXT_LENGTH`. Set the context length to the same in Ollama's own
settings if its app starts it. If a server has no model with the name in the settings, `pony models`
and the app show the names that it has. vLLM needs `--enable-auto-tool-choice` and a
`--tool-call-parser` that fits the model.

In the desktop app, "Add a model" under Models in the settings asks what you use: an online service, a
server that already runs, or a model that Pony starts from a model file or with a command. In the file
it looks like this:

```toml
[models.small]
base_url = "http://127.0.0.1:8080"

[models.small.server]
program = "llama-server"
args = ["-m", "small.gguf", "--jinja", "-c", "65536", "--parallel", "2", "--port", "8080"]
# env = { CUDA_VISIBLE_DEVICES = "0" }
# folder = "/srv/models"               # where it runs
# stop = ["docker", "stop", "small"]   # if it goes on without the program that started it
```

llama-server shares its context between the conversations that it works on at once. With `-c 65536`
and `--parallel 2`, each one has 32K tokens. More sub-agents than `--parallel` allows only wait, so a
higher `agents.max_running` does not make them faster.

#### How many conversations a local server keeps

llama-server keeps only as many conversations ready as `--parallel` says. The main conversation, each
agent and the checks of `auto` mode take turns there. The others wait in normal memory, up to
`--cache-ram` (in MiB, 8192 if you do not set it). If that is too small, the server drops the oldest
one, and has to read all of it again later, which can take many seconds. Its log then says `making
room for prompt cache entry` with the size of what it dropped. Give it room for the main conversation
and all agents that work at once, for example `--cache-ram 8192` if each one takes 2 GB, as long as
the computer has that much memory free. This does not use graphics memory.

A model that can see also needs its file for pictures, which is often called `mmproj-….gguf`. Choose
it in the settings of the model, or add `--mmproj <file>` to the command. The file takes graphics
memory too, unless you also add `--no-mmproj-offload`. Then the processor reads the pictures, which
is slower. A lower `--image-max-tokens` makes that faster, but small details get lost. Pony notices
with the next message whether the server takes pictures. If it does not, or refuses one, the
conversation goes on without them.

A server that Pony started goes on when Pony ends. Pony only stops servers that it started itself, that
are a llama-server, or that you stop yourself with `pony models stop`.

### Other providers

Pony also speaks OpenAI's Chat Completions API, which OpenRouter, LM Studio, Ollama, vLLM and most
other servers have:

```toml
provider = "openai"
base_url = "https://openrouter.ai/api/v1"
api_key_env = "OPENROUTER_API_KEY"   # the variable with the key, if the server needs one
model = "qwen/qwen3-coder"
```

The effort goes to these servers too. If one does not take a level, Pony tries a lower one, and then lets
the model decide.

Without `base_url`, Pony uses OpenAI itself, with the key from `pony auth login --openai` or
`OPENAI_API_KEY`. `pony auth login --server <address>` saves a key for another server in the
system's credential store, so that it needs no variable. These settings only work in `~/.pony/config.toml`, because the server sees
everything. Pony only knows the prices of Claude models. For another one, add `input_price` and
`output_price` to its table in `[models]`, in dollars per million tokens. The cost limits then count
it too.

## Instructions

Pony follows `AGENTS.md` and `CLAUDE.md` in the project, in the folders above it up to the top of the
repository, and in `~/.pony`.

## Memory

Pony can note things for later sessions, for example when you correct it or ask it to remember
something. It asks before it saves a note, because a note also counts in every later session. To
allow this in advance, add `memory` to the `allow` rules.

`/memory` shows the notes about the project and where they are. You can edit that file, which is in
`~/.pony/memory`. `memory = false` in the settings turns this off.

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

Pony looks in `.pony/skills`, `.agents/skills` and `.claude/skills`, both in the project and in your
user folder. `/skills` lists what it found.

## MCP servers

[MCP](https://modelcontextprotocol.io) servers give Pony more tools. A server is a program on your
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

- `pony mcp` shows whether they work and what they offer.
- `pony mcp add docs -- npx -y @example/docs-server` adds one, and `pony mcp disable docs` turns it
  off for a while. In the desktop app you can also paste the JSON that many servers show in their
  instructions.
- Each new tool asks. `mcp(tracker/get_*)` allows tools in advance.
- The programs run outside the sandbox, with your permissions.
- If the tools need a lot of context, the model looks them up when it needs them.
- A session keeps the tools that it started with, so a new server needs a new session.
- `pony mcp login tracker` signs you in in the browser, for servers that offer this, and
  `pony mcp logout tracker` forgets it. The sign-in is in the system's credential store. If a server
  does not let Pony register itself, set the `client_id` and `callback_port` that you registered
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
| `needs_approval` | when Pony waits for you | |
| `turn_end` | when the model is done | it goes on, at most three times |

The hook gets a JSON object as its input, with `event`, `cwd`, `mode`, `tool`, `input`, `output` or
`prompt`. What it writes to its error output is the reason. The model also sees the normal output of
`session_start` and `before_prompt`. If a hook fails in another way, Pony only warns you.

Hooks and MCP servers in the settings of a project only start after `pony trust`.

## What leaves your computer

Your messages, and the files and command output that the agent looks at, go to the Anthropic API,
or to the provider or server in your settings. MCP servers get the calls that are meant for them. A site that Pony loads a page from sees the
address of that page.
If you turn on access from phones, iroh's servers learn the address of your computer and may pass on
encrypted data between it and your phone.
Sessions and notes are stored unencrypted in `~/.pony`. There is no telemetry.

If a safety check of the model declines a request, the API may answer it with another Claude model.
The default model, Claude Opus 5.6, needs an organization with 30-day data retention.

## Development

```
cargo test    # sandbox tests are skipped if there is no sandbox
cargo clippy --all-targets
```

| Crate | |
|---|---|
| `pony-protocol` | commands and events between the engine and its clients |
| `pony-store` | saved sessions |
| `pony-providers` | model APIs |
| `pony-tools` | files, search, shell, task list and web pages |
| `pony-mcp` | tools from MCP servers |
| `pony-local` | starts and stops the servers of local models |
| `pony-apps` | opens and uses web pages, terminal programs and windows |
| `pony-sandbox` | limits for commands, one method per system |
| `pony-engine` | the agent loop, permissions and settings |
| `pony-daemon` | how the background process and its clients talk to each other |
| `pony-workspace` | changes, files, terminals and dev servers, for the desktop app |
| `pony-app` | what the desktop app does behind its window |
| `pony-phone` | the connection between a phone and the background process |
| `pony-cli` | the `pony` program |

The tests do not use the network or an API key. [evals](evals/README.md) has tasks that do need a model.
They measure how well Pony works with it, also compared with OpenCode.
