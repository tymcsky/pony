import { expect, test } from "vitest";
import { worksAlone } from "./subagents";

const HERE = "http://127.0.0.1:8080";
const models = {
  small: { base_url: HERE, sub_agents: false },
  big: { base_url: `${HERE}/v1`, provider: "openai" },
  cloud: { provider: "anthropic" },
};

test("a model without sub-agents shares its server with nobody", () => {
  expect(worksAlone({ models, model: "big" })).toBeUndefined();
  expect(worksAlone({ models, model: "small" })).toBe("small");
  expect(worksAlone({ models, model: "small", agents: { model: "big" } })).toBe("small");
  expect(worksAlone({ models, model: "small", agents: { model: "cloud" } })).toBeUndefined();
  expect(worksAlone({ models, model: "cloud", agents: { model: "small" } })).toBe("small");
  expect(worksAlone({})).toBeUndefined();
});

test("a name without settings stands for what the server has loaded", () => {
  const values = { models, base_url: HERE, model: "local" };
  const running = (name: string) => [{ name, state: "running" }];
  expect(worksAlone(values, running("small"))).toBe("small");
  expect(worksAlone(values, running("big"))).toBeUndefined();
  expect(worksAlone(values, [{ name: "small", state: "stopped" }])).toBeUndefined();
  expect(worksAlone({ ...values, base_url: "http://127.0.0.1:9000" }, running("small"))).toBeUndefined();
});
