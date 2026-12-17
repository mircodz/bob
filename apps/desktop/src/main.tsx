import React from "react";
import ReactDOM from "react-dom/client";
import { BobTransportProvider } from "@bob/ui";
import "@bob/ui/styles/fonts.css";
import "@bob/ui/styles/theme.css";
import { api } from "./api/tauri";
import { App } from "./App";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <BobTransportProvider value={api}>
      <App />
    </BobTransportProvider>
  </React.StrictMode>
);
