import path from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const normalizePath = (p: string) => p.replace(/\\/g, "/");
const sharedUiRoot = normalizePath(path.resolve(__dirname, "../../packages/ui"));
const appEntry = path.resolve(__dirname, "src/main.tsx");
const host = process.env.TAURI_DEV_HOST;

function resolveSharedUiDeps(): Plugin {
  return {
    name: "resolve-shared-ui-deps",
    async resolveId(source, importer, options) {
      if (
        importer &&
        normalizePath(importer).startsWith(sharedUiRoot) &&
        !source.startsWith(".") &&
        !source.startsWith("/") &&
        !source.startsWith("@bob/ui")
      ) {
        return this.resolve(source, appEntry, { ...options, skipSelf: true });
      }
      return null;
    },
  };
}

export default defineConfig({
  plugins: [resolveSharedUiDeps(), react()],
  clearScreen: false,
  resolve: {
    dedupe: ["react", "react-dom"],
    alias: {
      "@bob/ui": path.resolve(__dirname, "../../packages/ui/src"),
    },
  },
  server: {
    port: 1421,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1422,
        }
      : undefined,
    fs: {
      allow: [path.resolve(__dirname, "../..")],
    },
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
});
