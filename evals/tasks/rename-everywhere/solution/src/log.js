import * as users from "./user.js";

// getUserAgent has nothing to do with findUser.
export const getUserAgent = () => "test/1.0";
export const line = (id) => `${users.findUser(id).name} ${getUserAgent()}`;
