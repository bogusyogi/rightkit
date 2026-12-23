import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { userInfo } from "node:os";
import { basename, isAbsolute, join, resolve } from "node:path";
import { parseArgs } from "node:util";
import { check, interpolate } from "./check.mjs";
import { Session } from "./session.mjs";
import { StepsHost } from "./steps-host.mjs";
import { Ui, UserActive } from "./ui.mjs";

export { check, interpolate, Session, StepsHost, Ui, UserActive };

const HOST = { win32: "windows", darwin: "macos", linux: "linux" }[process.platform];
const ALIAS = { darwin: "macos" };
const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const STEP_KEYS = new Set(["kind", "label", "save", "expect", "until_timeout_s", "interval_ms", "always", "when"]);

class Journey {
  constructor(file, run) {
    this.settings = run;
    this.scenario = run.parse(readFileSync(file, "utf8"));
    this.folder = join(run.given.out, basename(file, ".scenario.toml"));
    mkdirSync(this.folder, { recursive: true });
    this.vars = new Map([["app_root", run.repo], ["evidence_dir", this.folder]]);
    this.steps = [];
  }

  unmet() {
    for (const requirement of this.scenario.requires ?? []) {
      const [kind, ...rest] = requirement.split(":");
      const value = rest.join(":");
      if (kind === "platform") {
        if ((ALIAS[value] ?? value) !== HOST) return { status: "other-platform", reason: requirement };
      } else if (kind !== "env" || !process.env[value]) return { status: "fail", reason: `unmet requirement ${requirement}` };
    }
  }

  async perform(kind, params, number) {
    if (kind === "ui_launch") {
      if (this.session) throw new Error("the app is already open in this scenario");
      this.session = new Session(this.settings.given, this.folder, this.settings.product);
      this.ui = new Ui(this.session);
      const opened = await this.session.open((params.mode ?? "hidden") === "hidden");
      if (params.ready) await this.ui.ui_wait({ selector: params.ready, state: "visible", timeout_s: 90 });
      return opened;
    }
    if (kind === "ui_stop") {
      const { session } = this;
      if (!session) throw new Error("the app is not open");
      this.session = undefined;
      return session.close();
    }
    if (kind === "sleep") {
      await pause(params.ms ?? 100);
      return { slept_ms: params.ms ?? 100 };
    }
    if (this.host.kinds.has(kind)) return this.host.run(kind, params);
    if (kind.startsWith("ui_") && typeof Ui.prototype[kind] === "function") {
      if (!this.session) throw new Error("the app is not open; add a ui_launch step first");
      return this.ui[kind](params, number);
    }
    throw new Error(`unknown step kind ${kind}`);
  }

  wanted(step) {
    if (!step.when) return true;
    try {
      return !["", "0", "false", "null", "undefined"].includes(String(interpolate(step.when, this.vars)));
    } catch {
      return false;
    }
  }

  async step(step, number) {
    const params = Object.fromEntries(Object.entries(step).filter(([key]) => !STEP_KEYS.has(key)));
    const wait = step.until_timeout_s ?? (step.kind === "ui_click" ? 10 : undefined);
    const deadline = Date.now() + (wait ?? 0) * 1000;
    for (;;) {
      try {
        const result = await this.perform(step.kind, interpolate(params, this.vars), number);
        for (const expect of step.expect ?? []) check(result, interpolate(expect, this.vars));
        if (step.save) this.vars.set(step.save, result);
        return;
      } catch (error) {
        const retry = wait !== undefined && !["ui_launch", "ui_stop"].includes(step.kind);
        if (error instanceof UserActive || !retry || Date.now() >= deadline) throw error;
        await pause(step.interval_ms ?? 250);
      }
    }
  }

  async run() {
    const unmet = this.unmet();
    if (unmet) return { name: this.scenario.name, ...unmet };
    const began = Date.now();
    const limit = began + (this.scenario.timeout_s ?? 900) * 1000;
    const verdict = { name: this.scenario.name, status: "pass" };
    this.host = new StepsHost(this.settings.given.steps, this.folder);
    try {
      await this.host.open();
      for (const [index, step] of this.scenario.step.entries()) {
        if (step.when && !step.always) throw new Error(`step ${index + 1}: when is only for an always step`);
        if (verdict.status !== "pass" && !step.always) continue;
        const started = Date.now();
        const record = { number: index + 1, kind: step.kind, label: step.label };
        this.steps.push(record);
        try {
          if (step.always && !this.wanted(step)) {
            record.skipped = step.when;
            continue;
          }
          if (started > limit && !step.always) throw new Error(`the scenario passed its ${this.scenario.timeout_s} s limit`);
          await this.step(step, index + 1);
        } catch (error) {
          if (verdict.status !== "pass") {
            verdict.cleanup = [verdict.cleanup, `${step.label}: ${error.message}`].filter(Boolean).join("; ");
            continue;
          }
          Object.assign(verdict, { status: error instanceof UserActive ? "blocked" : "fail", step: index + 1, label: step.label, reason: error.message });
          if (this.session) await this.session.shot("failure").catch((why) => (verdict.capture = why.message));
        } finally {
          record.ms = Date.now() - started;
        }
      }
    } catch (error) {
      Object.assign(verdict, { status: "fail", reason: error.message });
    } finally {
      if (this.session)
        await this.session.close().catch((error) => {
          verdict.cleanup = [verdict.cleanup, error.message].filter(Boolean).join("; ");
          if (verdict.status === "pass") verdict.status = "fail";
        });
      await this.host.close();
    }
    return { ...verdict, seconds: Math.round((Date.now() - began) / 1000), steps: this.steps };
  }
}

export async function runScenarios({ repo, parse, argv = process.argv.slice(2), ...product }) {
  const { values: given, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      ctl: { type: "string" },
      exe: { type: "string" },
      steps: { type: "string" },
      engine: { type: "string" },
      out: { type: "string" },
    },
  });
  for (const name of ["ctl", "exe", "steps", "engine", "out"])
    if (!given[name] || !isAbsolute(given[name])) throw new Error(`--${name} needs an absolute path`);
  if (!positionals.length) throw new Error("name at least one scenario file");

  const home = userInfo().homedir;
  Object.assign(process.env, HOST === "windows"
    ? { USERPROFILE: home, HOME: home, LOCALAPPDATA: join(home, "AppData", "Local"), APPDATA: join(home, "AppData", "Roaming") }
    : { HOME: home });

  const report = {
    commit: execFileSync("git", ["-C", repo, "rev-parse", "HEAD"], { encoding: "utf8" }).trim(),
    host: HOST,
    session: "installed",
    started: new Date().toISOString(),
    journeys: [],
  };
  for (const file of positionals) {
    const { steps, ...verdict } = await new Journey(resolve(file), { repo, parse, given, product }).run();
    report.journeys.push({ ...verdict, steps });
    writeFileSync(join(given.out, "report.json"), `${JSON.stringify(report, null, 1)}\n`);
    console.log(`${verdict.status.padEnd(14)} ${verdict.name}${verdict.reason ? `: ${verdict.step ? `step ${verdict.step} (${verdict.label}): ` : ""}${verdict.reason}` : ""}`);
  }
  process.exitCode = report.journeys.every(({ status }) => ["pass", "other-platform"].includes(status)) ? 0 : 1;
}
