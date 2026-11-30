import fs from "node:fs";
import { QaAdmissionError, assertInstalledQaAdmission, qaReceiptPath, readQaReceipt } from "./release-qa-receipt.mjs";

const HEX64 = /^[0-9a-f]{64}$/;

export function installedQaReceiptDigest({ repoRoot, releaseId, platform, readReceipt = readQaReceipt }) {
  const receipt = readReceipt(qaReceiptPath({ repoRoot, releaseId, platform, stage: "installed" }));
  return receipt && HEX64.test(receipt.digest ?? "") ? receipt.digest : null;
}

export function qualifyReuseProblem({ recorded, sealedNow, repoRoot, platform, configName, verify = defaultVerify, readFile = (f) => fs.readFileSync(f, "utf8") }) {
  if (!recorded?.ok) return "no passed qualify result is recorded";
  if (!sealedNow || recorded.manifestSha256 !== sealedNow.digest) return "the sealed bytes differ from the ones qualified";
  if (!HEX64.test(recorded.qaReceiptDigest ?? "")) return "the qualify record carries no protected QA receipt digest";
  if (verify === null) return null;
  try {
    const admitted = verify({ repoRoot, sealedNow, platform, configName, readFile });
    if (admitted?.digest !== recorded.qaReceiptDigest) return "the protected QA receipt on disk is not the one the qualify record names";
  } catch (error) {
    if (error instanceof QaAdmissionError) return `the protected installed-QA receipt no longer verifies: ${error.message}`;
    return `the protected installed-QA receipt could not be verified: ${error.message}`;
  }
  return null;
}

function defaultVerify({ repoRoot, sealedNow, platform, configName, readFile }) {
  const manifest = JSON.parse(readFile(sealedNow.manifest));
  return assertInstalledQaAdmission({ repoRoot, manifest, platform, configName });
}
