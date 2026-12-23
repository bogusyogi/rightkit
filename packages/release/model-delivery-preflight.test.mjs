import assert from "node:assert/strict";
import http from "node:http";
import test from "node:test";
import { preflightModelObjects, preflightModelWorker } from "./model-delivery-preflight.mjs";

const worker = {
  userAgent: "preflight-test/1",
  routes: [
    { path: "/private/a.tar.gz", status: [401], wwwAuthenticate: 'Bearer realm="models"' },
    { path: "/missing", status: [404] },
  ],
  grant: { path: "/v1/model-grants", body: { route: "/private/a.tar.gz" }, route: "/private/a.tar.gz", sizeBytes: 100 },
  bearerEnv: "TEST_BEARER",
  authenticated: [{ path: "/private/a.tar.gz", sizeBytes: 100 }],
};

async function serve(anonymousStatus, run) {
  const server = http.createServer((request, response) => {
    const auth = request.headers.authorization;
    if (request.url === "/v1/model-grants") return response.end(JSON.stringify({ token: "granted" }));
    if (request.url === "/missing") return response.writeHead(404).end();
    if (!auth) return response.writeHead(anonymousStatus).end();
    if (request.headers.range) return response.writeHead(206, { "content-range": "bytes 0-0/100" }).end("x");
    return response.writeHead(200, { "content-length": "100" }).end();
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try { await run(`http://127.0.0.1:${server.address().port}`); }
  finally { server.close(); }
}

test("the worker preflight passes a private route and prints no token", async () => {
  await serve(401, async (baseUrl) => {
    const lines = [];
    await preflightModelWorker({ ...worker, baseUrl }, { env: { TEST_BEARER: "secret-bearer" }, log: (line) => lines.push(line) });
    assert.equal(lines.at(-1), "authenticated model Worker preflight passed.");
    assert.doesNotMatch(lines.join("\n"), /secret-bearer|granted-token|Bearer /);
  });
});

test("the worker preflight fails on a route served without a token", async () => {
  await serve(200, async (baseUrl) => {
    await assert.rejects(preflightModelWorker({ ...worker, baseUrl }, { env: {}, log: () => {} }), /returned 200, expected one of 401/);
  });
});

test("the R2 preflight exits 2 without a token and names a missing config", async () => {
  const r2 = { accountId: "a", bucket: "b", objects: [{ key: "x/y/z.bin", sizeBytes: 1 }] };
  await assert.rejects(preflightModelObjects(r2, { env: {} }), (error) => error.exitCode === 2 && /CLOUDFLARE_API_TOKEN is not set/.test(error.message));
  await assert.rejects(preflightModelObjects(undefined, { env: {} }), /no modelDelivery\.r2 section/);
});
