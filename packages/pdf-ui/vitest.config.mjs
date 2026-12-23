import { defineConfig } from "vite";

// A test that needs a page says so in its first line: // @vitest-environment jsdom
export default defineConfig({
  oxc: { jsx: { runtime: "automatic" } },
  test: { environment: "node", include: ["test/**/*.test.{ts,tsx}"] },
});
