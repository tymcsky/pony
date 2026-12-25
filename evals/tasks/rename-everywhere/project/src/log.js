import * as users from "./user.js";

// getUserAgent has nothing to do with getUser.
export const getUserAgent = () => "test/1.0";
export const line = (id) => `${users.getUser(id).name} ${getUserAgent()}`;
