import { cleanupOutdatedCaches, precacheAndRoute } from "workbox-precaching";

interface SwWindowClient {
  url: string;
  focused: boolean;
  focus(): Promise<SwWindowClient>;
  navigate?(url: string): Promise<SwWindowClient | null>;
}

interface SwClients {
  matchAll(options?: {
    type?: "window" | "worker" | "sharedworker" | "all";
    includeUncontrolled?: boolean;
  }): Promise<SwWindowClient[]>;
  openWindow(url: string): Promise<SwWindowClient | null>;
}

interface SwExtendableEvent extends Event {
  waitUntil(f: Promise<unknown>): void;
}

interface SwPushEvent extends SwExtendableEvent {
  data: {
    json(): unknown;
    text(): string;
  } | null;
}

interface SwNotificationEvent extends SwExtendableEvent {
  notification: Notification;
}

interface SwGlobal {
  __WB_MANIFEST: Array<{ url: string; revision: string | null }>;
  location: Location;
  clients: SwClients;
  registration: ServiceWorkerRegistration;
  skipWaiting(): Promise<void>;
  addEventListener(type: "install", listener: (event: SwExtendableEvent) => void): void;
  addEventListener(type: "activate", listener: (event: SwExtendableEvent) => void): void;
  addEventListener(type: "push", listener: (event: SwPushEvent) => void): void;
  addEventListener(
    type: "notificationclick",
    listener: (event: SwNotificationEvent) => void,
  ): void;
}

interface PushPayload {
  kind?: string;
  title?: string;
  body?: string;
  session_id?: string;
  request_id?: string;
  url?: string;
}

const sw = self as unknown as SwGlobal;

cleanupOutdatedCaches();
precacheAndRoute((self as unknown as SwGlobal).__WB_MANIFEST);

sw.addEventListener("install", () => {
  void sw.skipWaiting();
});

sw.addEventListener("activate", (event) => {
  event.waitUntil(
    sw.clients.matchAll({ type: "window", includeUncontrolled: true }).then(() => undefined),
  );
});

sw.addEventListener("push", (event) => {
  let payload: PushPayload = {};
  if (event.data) {
    try {
      payload = event.data.json() as PushPayload;
    } catch {
      payload = { body: event.data.text() };
    }
  }

  const title = payload.title ?? "letcode";
  const body = payload.body ?? "New activity";
  const url = payload.url ?? "/";
  const tag = payload.request_id ?? payload.kind ?? "letcode-notification";

  event.waitUntil(
    sw.registration.showNotification(title, {
      body,
      tag,
      icon: "/pwa-192x192.png",
      badge: "/pwa-192x192.png",
      data: { url },
    }),
  );
});

sw.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const targetUrl =
    (event.notification.data as { url?: string } | undefined)?.url ?? "/";

  event.waitUntil(
    sw.clients
      .matchAll({ type: "window", includeUncontrolled: true })
      .then(async (clientList) => {
        for (const client of clientList) {
          if (new URL(client.url).origin === sw.location.origin) {
            await client.focus();
            if (client.navigate && new URL(client.url).pathname !== targetUrl) {
              await client.navigate(targetUrl);
            }
            return;
          }
        }
        await sw.clients.openWindow(targetUrl);
      }),
  );
});
