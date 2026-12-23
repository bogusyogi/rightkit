import type { RuntimeTab } from "./runtimePaneTypes.js";

export const RUNTIME_TABS: RuntimeTab[] = [
  "context",
  "taste",
  "metrics",
  "rollouts",
  "finetuning",
  "proposals",
  "compare",
  "audit",
  "room",
  "memory",
  "messages",
  "observability",
  "harness",
  "specs",
  "recipes",
  "teams",
  "schedules",
  "triggers",
  "artifacts",
  "learning",
  "benchmarks",
  "taskgraph",
];

const RUNTIME_LAB_TABS: RuntimeTab[] = [
  "taste",
  "metrics",
  "rollouts",
  "finetuning",
  "proposals",
  "harness",
  "learning",
  "benchmarks",
];

export const RUNTIME_PICKER_TABS: RuntimeTab[] = RUNTIME_TABS.filter(
  (tab) => !RUNTIME_LAB_TABS.includes(tab),
);
