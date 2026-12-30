// Service worker of a Bocka without a server (LOCAL_ONLY, APP010): the app opens
// without a connection. It stores the app's own files, never a task: those are in
// IndexedDB, which this file does not touch.
'use strict';

const CACHE = 'bocka-app-1';
const HOME = '/';
const OFFLINE_PAGE = '/offline.html';
const FIXED = [
  HOME, OFFLINE_PAGE, '/offline.css', '/manifest.webmanifest', '/icons/icon.svg',
  '/icons/apple-touch-icon.png',
  '/pkg/bocka.css',
];
// How long the server may take to start answering before the stored file is used.
const PATIENCE = 4000;
// After that the stored files are used at once for this long: a page loads several
// files one after the other and would wait for each, and they belong together.
const BREAK = 60000;
let breakUntil = 0;

self.addEventListener('install', () => self.skipWaiting());

self.addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name !== CACHE) await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

// A page that runs sends the addresses of the files it runs with. All are fetched
// again and stored at once or not at all (`addAll`), so the stored files always
// belong to the same version.
self.addEventListener('message', (event) => {
  if (!Array.isArray(event.data)) return;
  const files = new Set(FIXED);
  for (const address of event.data.slice(0, 50)) {
    const url = new URL(address, self.location.origin);
    if (url.origin === self.location.origin && url.pathname.startsWith('/pkg/')) files.add(url.pathname);
  }
  event.waitUntil(
    (async () => {
      const cache = await caches.open(CACHE);
      await cache.addAll([...files].map((path) => new Request(path, { cache: 'no-cache' })));
      for (const stored of await cache.keys()) {
        if (!files.has(new URL(stored.url).pathname)) await cache.delete(stored);
      }
    })().catch(() => {}), // no connection: the files of the last time stay
  );
});

// The name of the stored file for a request, or null to leave the request alone.
function storedName(request) {
  if (request.method !== 'GET') return null;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return null;
  if (request.mode !== 'navigate') return url.pathname;
  const isGuide = url.pathname === '/doc' || url.pathname.startsWith('/doc/');
  return isGuide ? OFFLINE_PAGE : HOME;
}

// The server first, so a new version is used at once; the stored file when there is
// no answer in time.
async function answer(request, name) {
  const cache = await caches.open(CACHE);
  const stored = await cache.match(name, { ignoreVary: true });
  if (!stored) return fetch(request);
  if (Date.now() < breakUntil) return stored;
  let answered = false;
  const fresh = fetch(request)
    .catch(() => stored)
    .finally(() => { answered = true; });
  const late = new Promise((done) => {
    setTimeout(() => {
      if (!answered) breakUntil = Date.now() + BREAK;
      done(stored);
    }, PATIENCE);
  });
  return Promise.race([fresh, late]);
}

self.addEventListener('fetch', (event) => {
  const name = storedName(event.request);
  if (name) event.respondWith(answer(event.request, name));
});
