import { getUser } from "./user.js";

export const greet = (id) => `Hello, ${getUser(id).name}`;
