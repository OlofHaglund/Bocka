// Service worker: reminders (TK006) and the offline page (APP008).
// Reminders: the text comes from the server as plain strings and is passed to
// showNotification as title/body: no HTML is rendered, no URL is built from it,
// there are no actions or remote icons.
// Offline: only the two fixed files in OFFLINE_FILES are ever stored. Pages and
// server answers always come from the network and are never stored, so no task
// text stays on the device.
'use strict';

// Change the number whenever an offline file changes: browsers install a new
// worker, and store the files again, only when this file differs.
const OFFLINE_CACHE = 'bocka-offline-1';
const OFFLINE_PAGE = '/offline.html';
const OFFLINE_STYLE = '/offline.css';
const OFFLINE_FILES = [OFFLINE_PAGE, OFFLINE_STYLE];

self.addEventListener('install', (event) => {
  self.skipWaiting();
  event.waitUntil(
    (async () => {
      const cache = await caches.open(OFFLINE_CACHE);
      await cache.addAll(OFFLINE_FILES.map((path) => new Request(path, { cache: 'reload' })));
    })(),
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name !== OFFLINE_CACHE) await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

// The stored file to use when a request gets no answer, or null to leave the
// request alone. A download is left alone, so the offline page is never saved as
// a backup file, and so is a form sent without JavaScript.
function offlineFile(request) {
  if (request.method !== 'GET') return null;
  const url = new URL(request.url);
  if (url.origin !== self.location.origin) return null;
  if (url.pathname === OFFLINE_STYLE) return OFFLINE_STYLE;
  if (request.mode !== 'navigate' || url.pathname === '/settings/backup.json') return null;
  return OFFLINE_PAGE;
}

self.addEventListener('fetch', (event) => {
  const file = offlineFile(event.request);
  if (!file) return;
  event.respondWith(
    fetch(event.request).catch(async () => (await caches.match(file)) || Response.error()),
  );
});

// Reads the payload {"title": "...", "time": "HH:MM"} defensively: anything that
// is not text is dropped, and the lengths are capped.
function readPayload(event) {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch (e) {
    data = {};
  }
  const text = (value, max) => (typeof value === 'string' ? value.slice(0, max) : '');
  return { title: text(data.title, 250), time: text(data.time, 5), body: text(data.body, 60) };
}

self.addEventListener('push', (event) => {
  const { title, time, body } = readPayload(event);
  const shown = title || 'Task due';
  event.waitUntil(
    (async () => {
      await self.registration.showNotification(shown, { body: time || body });
      const pages = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      for (const page of pages) page.postMessage({ title, time });
    })(),
  );
});

// Focuses an open page or opens the home page; nothing from the payload is used.
self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  event.waitUntil(
    (async () => {
      const pages = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      for (const page of pages) {
        if (page.url.startsWith(self.location.origin) && 'focus' in page) return page.focus();
      }
      return self.clients.openWindow('/');
    })(),
  );
});
