import { findUser } from "./user.js";

export const names = (ids) => ids.map(findUser).map((user) => user.name);
