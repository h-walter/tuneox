import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { installTooltips } from "./tooltip";

// No webview menu (Reload, Inspect…) on right-click; TuneOx shows its own
// where it has one. Text fields keep theirs for copy and paste.
document.addEventListener("contextmenu", (e) => {
  if (!(e.target as HTMLElement).closest("input, textarea")) e.preventDefault();
});

installTooltips();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
