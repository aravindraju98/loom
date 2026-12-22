import { defineConfig } from "vite";
import preact from "@preact/preset-vite";

export default defineConfig({
  plugins: [preact()],
  clearScreen: false,
  server: { port: 1420, strictPort: true, watch: { ignored: ["**/src-tauri/**", "**/POLYRUNTIME/**"] } },
  // the editor loads its languages on demand: bundle them up front, or the dev server finds them on the first open,
  // restarts its dependency scan, and that open fails (no colours until a reload)
  optimizeDeps: {
    include: [
      "@codemirror/lang-javascript", "@codemirror/lang-json", "@codemirror/lang-rust", "@codemirror/lang-python", "@codemirror/lang-markdown",
      "@codemirror/lang-html", "@codemirror/lang-css", "@codemirror/lang-yaml",
    ],
  },
  build: { target: "es2022", outDir: "dist" },
});
