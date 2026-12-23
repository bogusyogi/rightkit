import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { PEM_PRIVATE_KEY, scanCrateForSecrets } from "./publish-cargo.mjs";

const header = (kind = "") => ["-----BEGIN ", kind, "PRIVATE KEY-----"].join("");
const footer = (kind = "") => ["-----END ", kind, "PRIVATE KEY-----"].join("");
const body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7VJTUt9Us8cKj";

test("a PEM private key is its header followed by key data; the header alone is a format marker", () => {
  for (const kind of ["", "RSA ", "EC ", "OPENSSH ", "ENCRYPTED "]) assert.ok(PEM_PRIVATE_KEY.test(`${header(kind)}\n${body}\n${footer(kind)}\n`), kind || "PKCS#8");
  assert.ok(PEM_PRIVATE_KEY.test(`${header()}\r\n${body}\r\n`), "CRLF");
  assert.ok(PEM_PRIVATE_KEY.test(`const k = "${header()}\\n${body}\\n${footer()}";`), "escaped \\n");
  assert.equal(PEM_PRIVATE_KEY.test(`&& text.starts_with("${header()}")\n&& text.ends_with("${footer()}")`), false);
  assert.equal(PEM_PRIVATE_KEY.test(`"the key is the text of the .p8 file, from BEGIN PRIVATE KEY to END PRIVATE KEY"`), false);
  assert.equal(PEM_PRIVATE_KEY.test(`${header()}\nthen paste the rest of the file here\n`), false);
  assert.equal(PEM_PRIVATE_KEY.test(`${header()}\nMIIE\n`), false);
});

test("a key behind a blank line or armor headers is found; armor with no body is not", () => {
  const armor = (kind, ...lines) => [["-----BEGIN ", kind, "PRIVATE KEY", kind === "PGP " ? " BLOCK" : "", "-----"].join(""), ...lines].join("\n");
  const data = "A".repeat(64);
  const encrypted = armor("RSA ", "Proc-Type: 4,ENCRYPTED", "DEK-Info: AES-128-CBC,0123456789ABCDEF", "", data);
  for (const text of [armor("PGP ", "", data), armor("PGP ", "Version: made-up 1.0", "", data), encrypted]) {
    for (const form of [text, text.replaceAll("\n", "\r\n"), JSON.stringify(text)]) assert.ok(PEM_PRIVATE_KEY.test(form), form);
  }
  for (const text of [armor("PGP ", "", "-----END"), armor("RSA ", "Proc-Type: 4,ENCRYPTED", ""), armor("", "", "paste the key here")]) assert.equal(PEM_PRIVATE_KEY.test(text), false, text);
});

test("the crate scan flags a file holding a key and passes one that only names the markers", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pem-scan-"));
  try {
    fs.mkdirSync(path.join(dir, "src"));
    fs.writeFileSync(path.join(dir, "src", "push_key.rs"), `fn valid_p8(text: &str) -> bool {\n    text.starts_with("${header()}") && text.ends_with("${footer()}")\n}\n`);
    assert.deepEqual(scanCrateForSecrets(dir), []);
    fs.writeFileSync(path.join(dir, "src", "leak.rs"), `const KEY: &str = "${header()}\\n${body}\\n${footer()}";\n`);
    assert.deepEqual(scanCrateForSecrets(dir), ["src/leak.rs"]);
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
});
