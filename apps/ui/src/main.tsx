import "@fontsource-variable/hanken-grotesk";
import "@fontsource-variable/jetbrains-mono";
import "@xterm/xterm/css/xterm.css";
import "./styles.css";
import "./settings.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { connect } from "./backend";
import { describeError, start, useStore } from "./store";
import { App } from "./ui/App";

connect()
  .then(start)
  .catch((error) => useStore.setState({ connection: "lost", connectionError: describeError(error) }));

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
