import { defineConfig } from "vite";

// Tauri expects a fixed port in development and reads the built files from dist/.
export default defineConfig({
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/target/**"] } },
  build: { target: "es2022", outDir: "dist", emptyOutDir: true },
});
