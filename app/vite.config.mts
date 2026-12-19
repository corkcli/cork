import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// The renderer. Loaded from Vite's dev server while developing and from
// dist/ (file://) in the packaged app, hence the relative base.
export default defineConfig({
  base: "./",
  plugins: [react()],
  build: { outDir: "dist", emptyOutDir: true, target: "chrome140", chunkSizeWarningLimit: 4096 },
  server: { port: 5199, strictPort: true },
});
