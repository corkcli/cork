import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import "../shared/api";
import { App } from "./App";
import "./styles.css";

const platform = window.cork?.platform ?? "";
document.body.classList.add(platform === "darwin" ? "mac" : platform === "win32" ? "win" : "linux");

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
