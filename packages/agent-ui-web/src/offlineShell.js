// Service worker half of an installable web client: keeps the page's own files for offline use.
// Load it with importScripts() from the worker file the host serves, then call serveOfflineShell once.
"use strict";

// cache: name of the store, ending in its version (`shell-2`); a new version drops the older ones. Other stores are left alone.
// shell: paths stored at install, with the static files the fallback page names. fallback: the page shown when a navigation fails.
// assets: path prefixes of the host's static files.
// Only shell and asset paths are ever read from or written to the store. Every other request, a
// daemon call included, is left to the network, so a new daemon route needs no entry here.
globalThis.serveOfflineShell = function serveOfflineShell({ cache, shell, fallback, assets }, worker = globalThis) {
  const { caches } = worker;
  const isStatic = (path) => shell.includes(path) || assets.some((prefix) => path.startsWith(prefix));

  worker.addEventListener("install", (event) => {
    event.waitUntil(install().then(() => worker.skipWaiting()));
  });

  // The fallback page is of no use without the scripts and styles it names, and their names change
  // with every build, so they are read from the page itself.
  async function install() {
    const store = await caches.open(cache);
    await store.addAll(shell);
    const page = await (await store.match(fallback)).text();
    const named = [...page.matchAll(/\b(?:src|href)\s*=\s*["']([^"']+)["']/g)]
      .map(([, path]) => new URL(path, new URL(fallback, worker.location.origin)))
      .filter((url) => url.origin === worker.location.origin && isStatic(url.pathname) && !shell.includes(url.pathname))
      .map((url) => url.pathname + url.search);
    await store.addAll([...new Set(named)]);
  }

  // Stores of the host page share the origin: only this name under another version is ours.
  const family = cache.replace(/[\d.]+$/, "");
  const isOlder = (name) => name !== cache && name.startsWith(family) && /^[\d.]+$/.test(name.slice(family.length));

  worker.addEventListener("activate", (event) => {
    event.waitUntil(
      caches.keys()
        .then((names) => Promise.all(names.filter(isOlder).map((name) => caches.delete(name))))
        .then(() => worker.clients.claim()),
    );
  });

  async function load(request) {
    const kept = await caches.match(request, { cacheName: cache });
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
    if (request.mode === "navigate") event.respondWith(worker.fetch(request).catch(() => caches.match(fallback, { cacheName: cache })));
    else if (isStatic(url.pathname)) event.respondWith(load(request));
  });
};
