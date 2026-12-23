import { defineConfig } from "vitest/config";

// The DOM tests. The files under test/ run on the built package with node:test.
export default defineConfig({
  oxc: { jsx: { runtime: "automatic" } },
  resolve: { dedupe: ["react", "react-dom"] },
  test: { environment: "jsdom", include: ["src/**/*.test.tsx"], setupFiles: ["./src/test-setup.ts"] },
});
