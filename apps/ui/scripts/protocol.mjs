// Writes src/protocol.gen.ts from the Rust types in crates/pony-protocol.
//
//   npm run protocol                 asks the `pony` of this repository for the schema
//   npm run protocol -- schema.json  reads it from a file
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { compile } from "json-schema-to-typescript";

const file = process.argv[2];
const text = file
  ? readFileSync(file, "utf8")
  : execFileSync("cargo", ["run", "--quiet", "-p", "pony-cli", "--", "schema"], {
      cwd: new URL("../../..", import.meta.url),
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
const schemas = JSON.parse(text);

// One schema for both, so that shared types appear once.
const types = {
  Command: schemas.command,
  EventEnvelope: schemas.event,
  SessionInfo: schemas.session_info,
  ProjectInfo: schemas.project_info,
  CommandOutput: schemas.command_output,
  ContextUse: schemas.context_use,
  Missed: schemas.missed,
  SettingsInfo: schemas.settings_info,
  KeyInfo: schemas.key_info,
  ServerInfo: schemas.server_info,
  AgentFiles: schemas.agent_files,
  LocalStatus: schemas.local_status,
  ModelFile: schemas.model_file,
  ServerCommand: schemas.server_command,
  PhoneStatus: schemas.phone_status,
  PhoneLink: schemas.phone_link,
  PullStatus: schemas.pull_status,
  ScheduledTask: schemas.scheduled_task,
  Project: schemas.project,
};
const $defs = Object.assign({}, ...Object.values(types).map((schema) => schema.$defs));
for (const [name, schema] of Object.entries(types)) {
  const { $defs: _, $schema, ...rest } = schema;
  $defs[name] = rest;
}
const root = {
  title: "Protocol",
  type: "object",
  additionalProperties: false,
  required: Object.keys(types),
  properties: Object.fromEntries(
    Object.keys(types).map((name) => [name, { $ref: `#/$defs/${name}` }]),
  ),
  $defs,
};
const code = await compile(root, "Protocol", {
  additionalProperties: false,
  bannerComment: "// Written by `npm run protocol`. Change crates/pony-protocol instead.",
  format: true,
  style: { printWidth: 100 },
});
writeFileSync(new URL("../src/protocol.gen.ts", import.meta.url), code);
