# Test tasks for the agent

These tasks show whether a change to Pony's prompts, tools or checks makes a model do better work, and how
Pony compares with OpenCode when both use the same model. Unlike the other tests, they need a real model, so
they are not part of CI.

```
node evals/run.mjs --runs 3 --label before      # all tasks, three times each
node evals/run.mjs --runs 3 --label after       # after the change
node evals/run.mjs compare evals/results/<before>.json evals/results/<after>.json

node evals/run.mjs --agent opencode --model <provider/model> --runs 3
```

It uses the `pony` in your `PATH` and the model from your settings. `--program` names another one, such as
`target/release/pony`, and `--model` and `--effort` change what it uses. On Windows, `--program` has to name the
`.exe` file of OpenCode. `--tasks a,b` does only some tasks, and `--tasks 'hard-*'` the ones that begin with `hard-`, `--minutes` sets how long a try can take (15), and
`--keep` leaves the folders for a look at them.

- **Chance is large.** The same agent can do a task once and fail the next time. The comparison says whether a
  difference is more than that. Three tries show large differences only, so use ten before you decide about a
  small one.
- **Large tasks count in part.** The ones that begin with `hard-` have many parts, and the report says how much
  of them is right, also if a try failed. This shows a difference with far fewer tries. Give them time, such as
  `--minutes 40` for a local model.
- **A local model does one thing at a time.** Close other sessions while this runs, or the times mean nothing.
- **The checks run what the agent wrote,** without a sandbox, in a new temporary folder. OpenCode runs commands
  without a sandbox too.

## Adding a task

Each folder in `tasks` is one task. Take something that went wrong in real use, and make it small. This
repository is public, so write new files for it instead of copying from a real project or chat.

| | |
|---|---|
| `prompt.md` | what the agent is asked |
| `project/` | the files that it starts with, or `setup.mjs`, which writes them |
| `check.mjs` | runs in the project afterwards, and throws if the result is wrong |
| `solution/` | files that solve it, or `solution.mjs`, which changes them |
| `needs.txt` | Node packages that the check needs. Without them the task is left out |

For a large task, call `points` from `lib/check.mjs` with a function for each part.

A check looks at what the result does, not at how it is written. `node --test evals/evals.test.mjs` shows that
each task fails at first and passes with its solution. It needs no model.
