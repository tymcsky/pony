# Working on Pony

Pony is a coding agent in Rust with a terminal, a desktop app and an Android app. The table under
"Development" in [README.md](README.md) says what each crate does.

## Structure

- Agent logic belongs in `pony-engine`. The terminal, the desktop app and the phone only send commands and
  draw events. What they share goes through `pony-protocol`.
- Only `pony-providers` knows what a model API looks like. Pony has to work with any model, including small
  local ones, so never rely on one model's name, size or habits elsewhere.
- Code for one operating system stays behind an interface that all of them share. Pony runs on Windows, Linux
  and macOS.

## Files and functions

- Aim for less than 500 lines in a file, and split it before it reaches 800, tests included. Split by what the
  parts do, not by length: `turn.rs` becomes `turn/…`, never `turn2.rs` or `utils.rs`.
- Some older files are longer. Do not add a new job to them: put it in a module of its own.
- A function does one thing. If it needs comments to mark its sections, those are functions.
- Return early instead of nesting deeply.

## Abstraction

- Abstract to make the code simpler to read: to hide a detail, to name an idea, or to keep a rule in one place.
- Wait for the second or third real use before you generalize. No traits, options or layers for a future need.
- Look for an existing helper before you write one, and for a standard library function before you add a
  dependency.
- Use types to rule out wrong states: an enum instead of several booleans or a string.
- Keep things private unless another module needs them. Delete unused code instead of commenting it out.

## Rust

- Return errors with `?`, and say what Pony tried to do. Libraries that callers match on use `thiserror`, the
  rest `anyhow`.
- `unwrap` is for tests and for locks. Elsewhere use `expect` with the reason why it cannot fail.
- Never ignore an error silently. If it does not matter, say why in a comment.
- Do not block in async code, and do not hold a lock across `.await`.
- Every `unsafe` block is small and has a `// SAFETY:` comment.
- Fix a warning rather than allowing it.

## TypeScript

- Avoid `any`. Put logic in plain `.ts` files with tests, and keep components for drawing.
- `protocol.gen.ts` is generated. After a change to `pony-protocol`, run `npm run protocol` in `apps/ui`.

## Comments and text

- Start a module with a short `//!` that says what it is for. Comments explain why, not what.
- Write for users in plain words, and update the README when something they see changes.

## Safety

- This repository is public. Never commit keys, passwords, personal details or private paths, also not in
  tests, logs or screenshots.
- Every action of the agent goes through the permission check. Treat files, web pages, tool results and model
  output as untrusted.

## Before you finish

- Test new behaviour, and give each bug fix a test that fails without it. Tests use no network and no API key.
- Keep a change to one topic, and leave unrelated code alone.
- These have to pass. Run the ones for what you changed:

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked    # no warnings
cargo test --workspace --locked
npm test --prefix apps/ui && npm run build --prefix apps/ui
```

`apps/desktop` and `apps/android/native` are workspaces of their own, so run the Cargo commands there too if you
change them. They also have lock files of their own: after a change to the dependencies of a crate, run
`cargo metadata` in both folders, and commit what it changed.
