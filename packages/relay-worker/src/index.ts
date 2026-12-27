import { owners } from "./access";
import type { Relay } from "./relay";

export { Relay } from "./relay";

export interface Env {
  RELAY: DurableObjectNamespace<Relay>;
  OWNERS: string;
  MONTHLY_GB: string;
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (request.method === "GET" && pathname === "/ping") {
      return new Response("pong", { headers: { "access-control-allow-origin": "*", "cache-control": "no-store" } });
    }
    if (request.method === "GET" && pathname === "/generate_204") return new Response(null, { status: 204 });
    const relaying = request.method === "GET" && pathname === "/relay";
    if (relaying && request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return new Response("expected a websocket", { status: 426 });
    }
    const changing = request.method === "POST" && pathname === "/access";
    if (!relaying && !changing) return new Response("not found", { status: 404 });
    if (owners(env.OWNERS).size === 0) return new Response("no owner device is set", { status: 503 });
    return env.RELAY.get(env.RELAY.idFromName("relay")).fetch(request);
  },
} satisfies ExportedHandler<Env>;
