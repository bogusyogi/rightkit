// The Windows signer's credential, judged offline. Windows signing authenticates as one dedicated Entra service principal (orthic-dell-artifact-signer) with a
// certificate, through Azure.CodeSigning.Dlib's EnvironmentCredential: no sign-in, no token cache, no desktop session. This reads the three variables and the PEM,
// never the private key, and says exactly what is missing or expired.
import { X509Certificate } from "node:crypto";

export const SIGNER_ENV = Object.freeze(["AZURE_TENANT_ID", "AZURE_CLIENT_ID", "AZURE_CLIENT_CERTIFICATE_PATH"]);
export const SIGNER_NAME = "orthic-dell-artifact-signer";
export const WARN_DAYS = 30;
const DAY = 86_400_000;

/** { ok, problems, warnings, notAfter, daysLeft } for the signer credential; `env` reads a variable, `exists` a path, `readFile` the PEM text. */
export function checkSignerCredential({ env, exists, readFile, now = Date.now() }) {
  const problems = [];
  const warnings = [];
  for (const name of SIGNER_ENV) if (!env(name)) problems.push(`${name} is not set (the ${SIGNER_NAME} service principal's EnvironmentCredential needs ${SIGNER_ENV.join(", ")})`);
  const pem = env("AZURE_CLIENT_CERTIFICATE_PATH");
  if (!pem) return { ok: false, problems, warnings, notAfter: null, daysLeft: null };
  if (!exists(pem)) { problems.push(`the ${SIGNER_NAME} certificate ${pem} does not exist (AZURE_CLIENT_CERTIFICATE_PATH)`); return { ok: false, problems, warnings, notAfter: null, daysLeft: null }; }
  let notAfter = null;
  let daysLeft = null;
  try {
    const text = String(readFile(pem));
    const cert = /-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/.exec(text)?.[0];
    if (!cert) throw new Error("no CERTIFICATE block");
    if (!/-----BEGIN (?:ENCRYPTED |RSA |EC )?PRIVATE KEY-----/.test(text)) problems.push(`${pem} holds a certificate but no private key; EnvironmentCredential signs with the key in the same PEM`);
    notAfter = new Date(new X509Certificate(cert).validTo);
    daysLeft = Math.floor((notAfter.getTime() - now) / DAY);
    if (daysLeft < 0) problems.push(`the ${SIGNER_NAME} certificate expired on ${notAfter.toISOString().slice(0, 10)} (${-daysLeft} day(s) ago): create a new one with az ad app credential reset --id <appId> --create-cert --years 2 and replace ${pem}`);
    else if (daysLeft < WARN_DAYS) warnings.push(`the ${SIGNER_NAME} certificate expires on ${notAfter.toISOString().slice(0, 10)} (${daysLeft} day(s)): renew it before then`);
  } catch (error) {
    problems.push(`${pem} is not a readable PEM certificate (${error.message})`);
  }
  return { ok: problems.length === 0, problems, warnings, notAfter, daysLeft };
}
