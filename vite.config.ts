import { defineConfig } from "vite";

// Tauri expects a fixed port and wants to see Rust errors in the terminal.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  build: { target: "es2021" },
});
