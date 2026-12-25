import defaults from "../config/default.json" with { type: "json" };
import production from "../config/production.json" with { type: "json" };

export const settings = (env = process.env.APP_ENV) =>
  env === "production" ? { ...defaults, ...production } : defaults;
