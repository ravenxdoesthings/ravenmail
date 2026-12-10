// Receives Web Push messages and shows them as OS notifications,
// even when no Ravenmail tab is open (as long as the browser is running).
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

self.addEventListener("push", (event) => {
  let d = {};
  try {
    d = event.data ? event.data.json() : {};
  } catch {
    d = { body: event.data ? event.data.text() : "" };
  }
  event.waitUntil(
    self.registration.showNotification(d.title || "Ravenmail", {
      body: d.body || "",
      tag: d.uid ? `mail-${d.uid}` : "ravenmail",
      icon: "/favicon.png",
      data: { uid: d.uid },
    }),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(
    (async () => {
      const wins = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      for (const w of wins) if ("focus" in w) return w.focus();
      return self.clients.openWindow("/");
    })(),
  );
});
