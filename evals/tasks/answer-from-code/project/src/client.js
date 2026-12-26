import { settings } from "./settings.js";

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

export async function request(send) {
  const { tries, timeout, pause } = settings();
  for (let attempt = 1; ; attempt++) {
    try {
      return await send({ timeout });
    } catch (error) {
      if (attempt === tries) throw error;
      // Each pause is twice as long as the one before.
      await sleep(pause * 2 ** (attempt - 1));
    }
  }
}
