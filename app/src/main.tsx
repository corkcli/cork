import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import "../shared/api";
import { App } from "./App";
import "./styles.css";
import "./workbench.css";
import "./studio.css";

const platform = window.cork?.platform ?? "";
// VS Code's theme writes its colours as CSS variables on .monaco-workbench:
// the whole window is one, so every part of it follows the theme
document.body.classList.add("monaco-workbench", platform === "darwin" ? "mac" : platform === "win32" ? "windows" : "linux");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
