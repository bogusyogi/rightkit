// Tests for Trusted Types worker construction (`createTrustedWorker` and `WORKER_TRUSTED_TYPE_POLICY`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { createTrustedWorker, WORKER_TRUSTED_TYPE_POLICY } from "./trusted-worker.js";

interface FakeTrustedScriptURL {
  readonly brand: "TrustedScriptURL";
  readonly value: string;
  toString(): string;
}

function withGlobals(
  overrides: { location?: { origin: string }; trustedTypes?: unknown; Worker?: unknown },
  run: () => void,
): void {
  const g = globalThis as Record<string, unknown>;
  const saved = new Map<string, PropertyDescriptor | undefined>();
  for (const key of ["location", "trustedTypes", "Worker"] as const) {
    saved.set(key, Object.getOwnPropertyDescriptor(g, key));
    if (key in overrides) {
      if (overrides[key] === undefined) {
        delete g[key];
      } else {
        Object.defineProperty(g, key, { value: overrides[key], configurable: true, writable: true });
      }
    }
  }
  try {
    run();
  } finally {
    for (const [key, desc] of saved) {
      if (desc === undefined) delete g[key];
      else Object.defineProperty(g, key, desc);
    }
  }
}

test("createTrustedWorker registers rightkit-worker once, reuses the cached policy, and passes TrustedScriptURL to Worker", () => {
  const createdPolicies: string[] = [];
  const workerCalls: Array<{ script: unknown; options: WorkerOptions | undefined }> = [];

  class FakeWorker {
    constructor(script: unknown, options?: WorkerOptions) {
      workerCalls.push({ script, options });
    }
  }

  const fakeTrustedTypes = {
    createPolicy(name: string, rules: { createScriptURL(input: string): string }) {
      if (createdPolicies.includes(name)) throw new TypeError(`Duplicate policy ${name}`);
      createdPolicies.push(name);
      return {
        createScriptURL(input: string): FakeTrustedScriptURL {
          const checked = rules.createScriptURL(input);
          return { brand: "TrustedScriptURL", value: checked, toString: () => checked };
        },
      };
    },
  };

  withGlobals(
    { location: { origin: "https://vault.example.test" }, trustedTypes: fakeTrustedTypes, Worker: FakeWorker },
    () => {
      const w1 = createTrustedWorker("/assets/vault.worker-abc.js", { type: "module", name: "ward-vault" });
      const w2 = createTrustedWorker("/src/vault.worker.ts?worker_file&type=module", { type: "module", name: "ward-enroll" });
      const w3 = createTrustedWorker(new URL("https://vault.example.test/assets/enroll-xyz.js"), { type: "module" });
      assert.ok(w1 instanceof FakeWorker);
      assert.ok(w2 instanceof FakeWorker);
      assert.ok(w3 instanceof FakeWorker);
    },
  );

  assert.deepEqual(createdPolicies, [WORKER_TRUSTED_TYPE_POLICY]);
  assert.equal(workerCalls.length, 3);
  assert.deepEqual(workerCalls[0], {
    script: { brand: "TrustedScriptURL", value: "https://vault.example.test/assets/vault.worker-abc.js", toString: (workerCalls[0]!.script as FakeTrustedScriptURL).toString },
    options: { type: "module", name: "ward-vault" },
  });
  assert.equal((workerCalls[1]!.script as FakeTrustedScriptURL).brand, "TrustedScriptURL");
  assert.equal((workerCalls[1]!.script as FakeTrustedScriptURL).value, "https://vault.example.test/src/vault.worker.ts?worker_file&type=module");
  assert.equal((workerCalls[2]!.script as FakeTrustedScriptURL).value, "https://vault.example.test/assets/enroll-xyz.js");
});

test("createTrustedWorker falls back to validated URL when trustedTypes is absent", () => {
  const seen: unknown[] = [];
  class FakeWorker {
    constructor(script: unknown) {
      seen.push(script);
    }
  }
  withGlobals(
    { location: { origin: "https://vault.example.test" }, trustedTypes: undefined, Worker: FakeWorker },
    () => {
      const url = new URL("https://vault.example.test/assets/worker.js");
      createTrustedWorker(url, { type: "module" });
      createTrustedWorker("/assets/vault.worker-abc.js", { type: "module" });
      assert.equal(seen.length, 2);
      assert.equal(seen[0], url);
      assert.ok(seen[1] instanceof URL);
      assert.equal((seen[1] as URL).href, "https://vault.example.test/assets/vault.worker-abc.js");
    },
  );
});

test("createTrustedWorker refuses cross-origin, non-http(s), scheme-relative, traversal, credentials, fragment, and non-script URLs", () => {
  let constructed = 0;
  let capturedRule: ((input: string) => string) | undefined;
  class FakeWorker {
    constructor() { constructed++; }
  }
  const fakeTrustedTypes = {
    createPolicy(_name: string, rules: { createScriptURL(input: string): string }) {
      capturedRule = rules.createScriptURL;
      return { createScriptURL: (input: string) => ({ toString: () => rules.createScriptURL(input) }) };
    },
  };

  const badInputs: Array<URL | string> = [
    new URL("https://evil.example.test/assets/worker.js"),
    new URL("http://vault.example.test/assets/worker.js"),
    new URL("https://vault.example.test:8443/assets/worker.js"),
    new URL("javascript:alert(1)"),
    new URL("data:text/javascript,postMessage(1)"),
    new URL("blob:https://vault.example.test/1234-5678"),
    new URL("https://user:pass@vault.example.test/assets/worker.js"),
    new URL("https://vault.example.test/assets/worker.js#frag"),
    new URL("https://vault.example.test/assets/a%2fb.js"),
    new URL("https://vault.example.test/assets/a%5cb.js"),
    new URL("https://vault.example.test/assets/worker.mjs"),
    new URL("https://vault.example.test/index.html"),
    "",
    "//evil.example/a.js",
    "https://evil.example/a.js",
    "/assets/../worker.js",
    "/assets/%2e%2e/worker.js",
    "/assets\\worker.js",
    "javascript:alert(1)",
    "data:text/javascript,postMessage(1)",
    "blob:https://vault.example.test/1234",
  ];

  for (const trustedTypes of [fakeTrustedTypes, undefined]) {
    withGlobals(
      { location: { origin: "https://vault.example.test" }, trustedTypes, Worker: FakeWorker },
      () => {
        for (const bad of badInputs) {
          assert.throws(() => createTrustedWorker(bad), TypeError, `expected refusal for ${String(bad)}`);
        }
        assert.throws(() => createTrustedWorker(123 as unknown as URL), TypeError);
      },
    );
  }
  assert.equal(constructed, 0);

  // Trigger policy creation with a valid URL, then verify the policy's createScriptURL rule itself refuses raw traversal strings.
  withGlobals(
    { location: { origin: "https://vault.example.test" }, trustedTypes: fakeTrustedTypes, Worker: FakeWorker },
    () => {
      createTrustedWorker(new URL("https://vault.example.test/assets/worker.js"));
      assert.ok(capturedRule);
      for (const rawBad of [
        "https://vault.example.test/assets/../worker.js",
        "https://vault.example.test/assets/%2e%2e/worker.js",
        "https://vault.example.test/assets\\worker.js",
        "https://evil.example.test/assets/worker.js",
        "javascript:alert(1)",
        "data:text/javascript,1",
        "blob:https://vault.example.test/1",
      ]) {
        assert.throws(() => capturedRule!(rawBad), TypeError, `expected policy refusal for ${rawBad}`);
      }
    },
  );
  assert.equal(constructed, 1);
});
