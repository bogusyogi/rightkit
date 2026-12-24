import type { ContentTrust } from "./types/protocol-core.js";

/** Content from an untrusted tool source or from a remote agent is untrusted. */
export function isUntrustedContent(trust: ContentTrust): boolean {
  return trust === "toolUntrusted" || trust === "remoteAgentUntrusted";
}
