import { findUser } from "./user.js";

export const greet = (id) => `Hello, ${findUser(id).name}`;
