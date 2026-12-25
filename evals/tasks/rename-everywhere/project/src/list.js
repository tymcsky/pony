import { getUser } from "./user.js";

export const names = (ids) => ids.map(getUser).map((user) => user.name);
