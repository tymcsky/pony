import "@fontsource-variable/hanken-grotesk";
import "@fontsource-variable/jetbrains-mono";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import "./settings.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { connect } from "./backend";
import { describeError, goBack, start, useStore } from "./store";
import { App } from "./ui/App";
import { Guard } from "./ui/Guard";
import { isPhone } from "./platform";

if (isPhone) {
  document.documentElement.classList.add("phone");
  // An app keeps its size when two fingers touch it.
  document.querySelector('meta[name="viewport"]')?.setAttribute("content", "width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no");
  Object.assign(window, { ponyBack: goBack });
}

connect()
  .then(start)
  .catch((error) => useStore.setState({ connection: "lost", connectionError: describeError(error) }));

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <Guard what="The window">
      <App />
    </Guard>
  </StrictMode>,
);
