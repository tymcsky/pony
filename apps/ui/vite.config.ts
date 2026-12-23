import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";
import { version } from "./scripts/version.mjs";

export default defineConfig({
  plugins: [react()],
  define: { __VERSION__: JSON.stringify(version().full) },
  server: { port: 5199, strictPort: true, host: "127.0.0.1", fs: { allow: ["../.."] } },
  build: { target: "es2023", chunkSizeWarningLimit: 2000 },
});
