#!/usr/bin/env node
// Which crates of one check run share a machine. Every machine spends about a minute on set-up and then builds the crates' common
// dependencies again, so small crates are checked one after another on one machine, each as a step of its own.
//   check-batches.mjs <system> <width>   reads the plan's matrix from MATRIX; prints { "matrix": <one crate per machine>, "batches": <shared>,
//                                        "width": <machines at once of matrix>, "batchWidth": <of batches> }
// The two matrices are two jobs that start side by side, and GitHub limits each by itself: their widths together are the width asked for.
// A crate that needs a set-up of its own (Chrome, the Vulkan SDK, Windows Search) keeps its machine. check-minutes.json holds the measured
// minutes of each crate's check (median of its passed jobs); an old or missing value only makes the machines finish less evenly.
import fs from "node:fs";
import { pathToFileURL } from "node:url";
import { needsChrome } from "./provision-chrome.mjs";

/** The steps of the check-batch job that take a crate. */
export const SLOTS = 8;
const UNKNOWN_MINUTES = 5;
const LEAST_MINUTES = 10;
const MOST_MINUTES = 40;

/** Whether the check job has a set-up step for this crate alone, which the shared machine does not have. */
export function needsOwnMachine(crate) {
  return crate.startsWith("rightkit-tts") || crate === "rightkit-fsindex" || needsChrome({ rust: { test: [crate] } });
}

/**
 * Splits the entries of a plan. A machine is filled to the share that keeps `width` machines busy, within LEAST and MOST minutes. At least
 * one entry stays in `matrix`: GitHub refuses a job whose matrix is empty, and the check job starts on every check. With a width of 1 nothing
 * is shared: the two jobs need a machine each.
 */
export function shareMachines(entries, system, width, minutes) {
  if (width < 2) return { matrix: { include: entries }, batches: { include: [] }, width, batchWidth: 0 };
  const cost = (entry) => minutes[system]?.[entry.crate] ?? UNKNOWN_MINUTES;
  const shareable = entries.filter((entry) => !needsOwnMachine(entry.crate)).sort((a, b) => cost(b) - cost(a) || (a.crate < b.crate ? -1 : 1));
  if (shareable.length === entries.length) shareable.shift();
  const total = shareable.reduce((sum, entry) => sum + cost(entry), 0);
  const full = Math.min(MOST_MINUTES, Math.max(LEAST_MINUTES, total / width));
  const machines = [];
  for (const entry of shareable) {
    let machine = machines.find((one) => one.crates.length < SLOTS && one.minutes + cost(entry) <= full);
    if (!machine) machines.push((machine = { crates: [], minutes: 0 }));
    machine.crates.push(entry.crate);
    machine.minutes += cost(entry);
  }
  const shared = machines.filter((one) => one.crates.length > 1);
  // The split of the width under which the later of the two jobs ends first.
  const solo = entries.filter((entry) => !shared.some((one) => one.crates.includes(entry.crate))).map(cost);
  const ends = (list, machinesAtOnce) => Math.max(...list, list.reduce((sum, value) => sum + value, 0) / machinesAtOnce);
  let own = width;
  if (shared.length) {
    const load = shared.map((one) => one.minutes);
    const end = (count) => Math.max(ends(solo, count), ends(load, width - count));
    own = 1;
    for (let count = 2; count < width; count += 1) if (end(count) < end(own)) own = count;
  }
  const inShared = new Set(shared.flatMap((one) => one.crates));
  return {
    matrix: { include: entries.filter((entry) => !inShared.has(entry.crate)) },
    batches: { include: shared.map((one, i) => ({ batch: i + 1, ...Object.fromEntries(one.crates.map((crate, slot) => [`c${slot + 1}`, crate])) })) },
    width: own,
    batchWidth: width - own,
  };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [system, width] = process.argv.slice(2);
  if (!["linux", "macos", "windows"].includes(system) || !/^[1-9]\d*$/.test(width ?? "")) throw new Error("usage: MATRIX=<json> check-batches.mjs <linux|macos|windows> <width>");
  const minutes = JSON.parse(fs.readFileSync(new URL("./check-minutes.json", import.meta.url), "utf8"));
  process.stdout.write(`${JSON.stringify(shareMachines(JSON.parse(process.env.MATRIX).include, system, Number(width), minutes))}\n`);
}
