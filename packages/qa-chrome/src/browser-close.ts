export async function sendBrowserClose(wsEndpoint: string, timeoutMs: number): Promise<void> {
  timeoutMs = Math.floor(Math.min(timeoutMs, 2_000));
  if (!(timeoutMs > 0)) return;
  await new Promise<void>((resolve) => {
    let ws: WebSocket;
    const done = () => {
      clearTimeout(timer);
      try { ws.close(); } catch { /* closed */ }
      resolve();
    };
    const timer = setTimeout(done, timeoutMs);
    try {
      ws = new WebSocket(wsEndpoint);
    } catch {
      clearTimeout(timer);
      resolve();
      return;
    }
    ws.onopen = () => ws.send(JSON.stringify({ id: 1, method: 'Browser.close' }));
    ws.onmessage = done;
    ws.onclose = done;
    ws.onerror = done;
  });
}
