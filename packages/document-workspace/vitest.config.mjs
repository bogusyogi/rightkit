import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";

// A test that needs a page says so in its first line: // @vitest-environment jsdom
export default defineConfig({
  oxc: { jsx: { runtime: "automatic" } },
  // Hosts alias @rightkit-host to their project root; the tests use a fixture.
  resolve: { alias: { "@rightkit-host": fileURLToPath(new URL("./test/host-fixture", import.meta.url)) } },
  test: { environment: "node", include: ["test/**/*.test.{ts,tsx}"] },
});
