export function gatewayChannelReadiness(state: string): "pass" | "warn" | "block" {
  if (state === "ready") return "pass";
  return state === "notConfigured" || state === "blocked" ? "block" : "warn";
}
