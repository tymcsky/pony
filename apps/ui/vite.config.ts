import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [react()],
  server: { port: 5199, strictPort: true, host: "127.0.0.1", fs: { allow: ["../.."] } },
  build: { target: "es2023", chunkSizeWarningLimit: 2000 },
});
