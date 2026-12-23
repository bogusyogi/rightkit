// TestFlight distribution against a local HTTP server that answers like App Store Connect.
import assert from "node:assert/strict";
import http from "node:http";
import test from "node:test";
import { createAscClient, distributeToTestFlight, makeTestFlightInternalOnly, verifyTestFlightInternalOnly } from "./ios-testflight.mjs";

const GROUPS = [
  { id: "int", attributes: { name: "Team", isInternalGroup: true } },
  { id: "ext", attributes: { name: "Testers", isInternalGroup: false } },
];

async function asc(t, { groups = GROUPS, assigned = {}, externalState = "READY_FOR_BETA_SUBMISSION" } = {}) {
  const held = new Map(groups.map((group) => [group.id, new Set(assigned[group.id] ?? [])]));
  const submissions = [];
  const writes = [];
  const server = http.createServer(async (request, response) => {
    let body = "";
    for await (const chunk of request) body += chunk;
    const url = new URL(request.url, "http://localhost");
    const send = (value) => { response.writeHead(200, { "content-type": "application/json" }); response.end(JSON.stringify(value)); };
    if (request.method !== "GET") writes.push(`${request.method} ${url.pathname}`);
    const members = url.pathname.match(/^\/v1\/betaGroups\/([^/]+)\/relationships\/builds$/);
    if (url.pathname === "/v1/builds") return send({ data: [{ id: "b1", attributes: { version: "7", processingState: "VALID" }, relationships: { preReleaseVersion: { data: { id: "p1" } } } }], included: [{ type: "preReleaseVersions", id: "p1", attributes: { version: "1.0" } }] });
    if (url.pathname === "/v1/apps/123456/betaGroups") return send({ data: groups });
    if (members && request.method === "GET") return send({ data: [...held.get(members[1])].map((id) => ({ id })) });
    if (members) { held.get(members[1]).add("b1"); response.writeHead(204); return response.end(); }
    if (url.pathname === "/v1/builds/b1/relationships/betaGroups") {
      for (const item of JSON.parse(body).data) held.get(item.id).delete("b1");
      response.writeHead(204);
      return response.end();
    }
    if (url.pathname === "/v1/builds/b1/buildBetaDetail") return send({ data: { attributes: { internalBuildState: "IN_BETA_TESTING", externalBuildState: externalState } } });
    if (url.pathname === "/v1/betaAppReviewSubmissions" && request.method === "POST") { submissions.push({ id: "s1", attributes: { betaReviewState: "WAITING_FOR_REVIEW" } }); return send({ data: submissions[0] }); }
    if (url.pathname === "/v1/betaAppReviewSubmissions") return send({ data: submissions });
    response.writeHead(404);
    return response.end();
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const client = createAscClient({ tokenProvider: { get: () => "token" }, apiBase: `http://127.0.0.1:${server.address().port}` });
  let clock = 0;
  const options = { client, appId: "123456", marketingVersion: "1.0", buildNumber: "7", timeoutMs: 2, pollIntervalMs: 1, monotonic: () => clock, sleep: async () => { clock += 1; } };
  return { held, writes, options };
}

test("both named groups get the build and external Beta Review is submitted", async (t) => {
  const { held, writes, options } = await asc(t);
  const result = await distributeToTestFlight({ ...options, groups: ["Team", "Testers"], submitExternalBetaReview: true });
  assert.deepEqual([...held.values()].map((builds) => [...builds]), [["b1"], ["b1"]]);
  assert.ok(writes.includes("POST /v1/betaAppReviewSubmissions"));
  assert.deepEqual(result.groups.map((group) => [group.name, group.assigned]), [["Team", true], ["Testers", true]]);
  assert.deepEqual(result.betaReviewStates, ["WAITING_FOR_REVIEW"]);
});

test("an internal group with access to all builds stays in the evidence", async (t) => {
  const groups = [{ id: "int", attributes: { name: "Team", isInternalGroup: true, hasAccessToAllBuilds: true } }, GROUPS[1]];
  const { writes, options } = await asc(t, { groups, assigned: { int: ["b1"] }, externalState: "IN_BETA_TESTING" });
  const result = await distributeToTestFlight({ ...options, groups: ["Team", "Testers"] });
  assert.ok(!writes.includes("POST /v1/betaGroups/int/relationships/builds"));
  assert.deepEqual(result.groups.map((group) => [group.name, group.assigned, group.automatic]), [["Team", true, true], ["Testers", true, false]]);
});

test("an automatic group that never receives the build is a failure", async (t) => {
  const groups = [{ id: "int", attributes: { name: "Team", isInternalGroup: true, hasAccessToAllBuilds: true } }, GROUPS[1]];
  const { options } = await asc(t, { groups, externalState: "IN_BETA_TESTING" });
  await assert.rejects(distributeToTestFlight({ ...options, groups: ["Team", "Testers"] }), { code: "TESTFLIGHT_TIMEOUT" });
});

test("a configured group that does not exist fails before any write", async (t) => {
  const { writes, options } = await asc(t);
  await assert.rejects(distributeToTestFlight({ ...options, groups: ["Team", "Missing"] }), { code: "TESTFLIGHT_GROUP_MISSING" });
  assert.deepEqual(writes, []);
});

test("internal-only verification passes without writing and reports the states", async (t) => {
  const { writes, options } = await asc(t, { assigned: { int: ["b1"] } });
  const result = await verifyTestFlightInternalOnly(options);
  assert.deepEqual(writes, []);
  assert.equal(result.distributionPhase, "internal-validation");
  assert.equal(result.internalBuildState, "IN_BETA_TESTING");
  assert.deepEqual(result.groups.map((group) => group.assigned), [true, false]);
});

test("internal-only verification refuses external access and times out without internal access", async (t) => {
  const reached = await asc(t, { assigned: { int: ["b1"], ext: ["b1"] } });
  await assert.rejects(verifyTestFlightInternalOnly(reached.options), { code: "TESTFLIGHT_EXTERNAL_ASSIGNED" });
  const absent = await asc(t);
  await assert.rejects(verifyTestFlightInternalOnly(absent.options), { code: "TESTFLIGHT_TIMEOUT" });
});

test("making a build internal-only removes only the external groups", async (t) => {
  const { held, writes, options } = await asc(t, { assigned: { int: ["b1"], ext: ["b1"] } });
  const result = await makeTestFlightInternalOnly(options);
  assert.deepEqual(writes, ["DELETE /v1/builds/b1/relationships/betaGroups"]);
  assert.deepEqual([...held.get("int")], ["b1"]);
  assert.deepEqual([...held.get("ext")], []);
  assert.deepEqual(result.groups.map((group) => group.assigned), [true, false]);
});
