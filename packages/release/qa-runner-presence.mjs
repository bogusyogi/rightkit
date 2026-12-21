// Only runner enrollment policy changes require interactive confirmation.
// Neither journey execution nor publication calls this function.
import { spawnSync } from "./background-process.mjs";
import { requireWindowsPresence } from "./ownership-windows-presence.mjs";

const macApproval = `
ObjC.import('LocalAuthentication')
ObjC.import('Foundation')
function run(args) {
  const context = $.LAContext.alloc.init
  let finished = false, approved = false
  // LAPolicyDeviceOwnerAuthentication permits the native account-password fallback.
  context.evaluatePolicyLocalizedReasonReply(2, args[0], function(ok, error) {
    approved = ok === true || ok === 1
    finished = true
  })
  const deadline = Date.now() + 90000
  while (!finished && Date.now() < deadline) {
    $.NSRunLoop.currentRunLoop.runUntilDate($.NSDate.dateWithTimeIntervalSinceNow(0.1))
  }
  context.invalidate
  return finished && approved ? 'approved' : 'denied'
}`;

export function requireRunnerOwner({ platform, version, sha256 }) {
  if (!process.stdin.isTTY || !process.stdout.isTTY || process.env.SSH_CONNECTION || process.env.SSH_TTY) {
    throw new Error("Approve the runner from a local desktop terminal");
  }
  const summary = ["Approve RightKit QA runner", "rightkit-qa " + version, platform, "SHA-256 " + sha256].join("\n");
  if (process.platform === "win32" && platform === "win") return requireWindowsPresence({ summary });
  if (process.platform !== "darwin" || platform !== "mac") throw new Error("Approve on the runner's native desktop");
  const result = spawnSync("/usr/bin/osascript", ["-l", "JavaScript", "-e", macApproval, summary], {
    encoding: "utf8", timeout: 95000, env: { PATH: "/usr/bin:/bin" },
  });
  if (result.error || result.status !== 0 || result.stdout?.trim() !== "approved") {
    throw new Error("Owner authentication did not complete. Runner approval refused");
  }
}
