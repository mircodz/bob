import React from "react";
import ReactDOM from "react-dom/client";
import { BobTransportProvider } from "@bob/ui";
import "@bob/ui/styles/fonts.css";
import "@bob/ui/styles/theme.css";
import "./styles/mobile.css";
import { remoteApi } from "./api/remote";
import { App } from "./App";

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <BobTransportProvider value={remoteApi}>
      <App />
    </BobTransportProvider>
  </React.StrictMode>
);
