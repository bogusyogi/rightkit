// Service worker half of an installable web client: keeps the page's own files for offline use.
// Load it with importScripts() from the worker file the host serves, then call serveOfflineShell once.
"use strict";

// cache: name of the store; a new name drops what an older worker kept.
// shell: paths stored at install. fallback: the page shown when a navigation fails.
// assets: path prefixes of the host's static files.
// Only shell and asset paths are ever read from or written to the store. Every other request, a
// daemon call included, is left to the network, so a new daemon route needs no entry here.
globalThis.serveOfflineShell = function serveOfflineShell({ cache, shell, fallback, assets }, worker = globalThis) {
  const { caches } = worker;
  const isStatic = (path) => shell.includes(path) || assets.some((prefix) => path.startsWith(prefix));

  worker.addEventListener("install", (event) => {
    event.waitUntil(caches.open(cache).then((store) => store.addAll(shell)).then(() => worker.skipWaiting()));
  });

  worker.addEventListener("activate", (event) => {
    event.waitUntil(
      caches.keys()
        .then((names) => Promise.all(names.filter((name) => name !== cache).map((name) => caches.delete(name))))
        .then(() => worker.clients.claim()),
    );
  });

  async function load(request) {
    const kept = await caches.match(request);
    if (kept) return kept;
    const response = await worker.fetch(request);
    if (response.status === 200) {
      const copy = response.clone();
      caches.open(cache).then((store) => store.put(request, copy)).catch(() => {});
    }
    return response;
  }

  worker.addEventListener("fetch", (event) => {
    const { request } = event;
    const url = new URL(request.url);
    if (request.method !== "GET" || url.origin !== worker.location.origin) return;
    if (request.mode === "navigate") event.respondWith(worker.fetch(request).catch(() => caches.match(fallback)));
    else if (isStatic(url.pathname)) event.respondWith(load(request));
  });
};
