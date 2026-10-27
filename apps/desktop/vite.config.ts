import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

// Tauri expects a fixed dev port and must not clear the terminal.
export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  // states.test.tsx reads ../../docs/design-states.md (?raw), which sits outside the app root.
  server: { port: 1420, strictPort: true, fs: { allow: [".", "../../docs"] } },
  envPrefix: ["VITE_", "TAURI_ENV_"],
  build: { target: "safari16", outDir: "dist" },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test-setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    // Tests read theme.css as text (?raw); vitest would otherwise stub CSS to "".
    css: { include: [/theme\.css/] },
  },
});
