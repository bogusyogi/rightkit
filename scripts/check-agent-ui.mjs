#!/usr/bin/env node
// UI contracts for the agent-ui packages; apps run the same @rightkit/qa/ui-checks over their own files.
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { checkA11yContract, checkMarkupContract, checkMotion, checkTargetSize } from "../packages/qa/ui-checks.mjs";

const appRoot = resolve(dirname(fileURLToPath(import.meta.url)), "../packages");
const name = process.argv[2];
if (!name?.startsWith("agent-ui-")) {
  console.error("usage: check-agent-ui.mjs <agent-ui package directory>");
  process.exit(2);
}

const sources = `${name}/src/**/!(*.test).tsx`;
const stylesheet = name === "agent-ui-web" ? "agent-ui-web/src/index.css" : "agent-ui-core/src/index.css";
const prompts = "agent-ui-workbench/src/components/workbench";

const results = [
  checkA11yContract({
    appRoot,
    sources,
    stylesheet,
    announcer: `${prompts}/RunAnnouncer.tsx`,
    blockingPrompts: ["PermissionCard", "PlanPrompt", "QuestionPrompt"].map((file) => `${prompts}/${file}.tsx`),
  }),
  checkTargetSize({ appRoot, sources }),
  checkMotion({ appRoot, sources, stylesheet }),
];

if (name === "agent-ui-core") {
  results.push(
    checkMarkupContract({
      appRoot,
      tag: "a11y-screenreader",
      surfaces: [
        {
          file: "agent-ui-core/src/components/PaneErrorBoundary.tsx",
          checks: [
            { needle: 'role="alert"', rule: "errors-role", detail: "PaneErrorBoundary missing role alert" },
            {
              needle: 'aria-live="assertive"',
              rule: "errors-live",
              detail: "PaneErrorBoundary missing assertive live region",
            },
          ],
        },
      ],
      passed: "PaneErrorBoundary clean",
    }),
  );
}

process.exitCode = results.some(Boolean) ? 1 : 0;
