import { defineConfig } from "vite";

// The frontend is built once, by the workspace's setup step, into dist/, which the shell embeds.
export default defineConfig({
  clearScreen: false,
  build: { outDir: "dist", emptyOutDir: true },
});
