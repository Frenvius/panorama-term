import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1471,
    strictPort: true,
    fs: { allow: ["..", "../../.."] },
    watch: {
      ignored: ["**/.claude/**", "**/src-tauri/**", "**/sidecar-rs/**", "**/dist/**", "**/docs/**"],
    },
  },
  resolve: {
    alias: {
      "~": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
});
