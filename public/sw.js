// Service worker for reminders (TK006). It only shows push notifications.
// The text comes from the server as plain strings and is passed to
// showNotification as title/body: no HTML is rendered, no URL is built from it,
// there are no actions or remote icons. It caches nothing and makes no requests.
'use strict';

self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));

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
  return { title: text(data.title, 250), time: text(data.time, 5) };
}

self.addEventListener('push', (event) => {
  const { title, time } = readPayload(event);
  const shown = title || 'Task due';
  event.waitUntil(
    (async () => {
      await self.registration.showNotification(shown, { body: time });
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
