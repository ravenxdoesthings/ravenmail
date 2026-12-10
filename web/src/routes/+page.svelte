<script lang="ts">
  import { onMount } from "svelte";

  type Summary = { uid: number; subject: string; from: string; date: number; seen: boolean };
  type Full = Summary & { text: string | null; html: string | null };

  let authed: boolean | null = $state(null);
  let password = $state("");
  let loginError = $state("");
  let messages: Summary[] = $state([]);
  let current: Full | null = $state(null);
  let loadImages = $state(false);
  let loading = $state(false);
  let pushState: "unknown" | "unsupported" | "off" | "on" | "denied" = $state("unknown");

  async function api(path: string, init?: RequestInit) {
    const r = await fetch(path, init);
    if (r.status === 401) authed = false;
    return r;
  }

  async function refresh() {
    const r = await api("/api/messages?limit=100");
    if (r.ok) messages = await r.json();
  }

  async function login(e: Event) {
    e.preventDefault();
    loginError = "";
    const r = await fetch("/api/login", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ password }),
    });
    if (r.ok) {
      password = "";
      authed = true;
      initPush();
      await refresh();
    } else {
      loginError = "Wrong password";
    }
  }

  async function logout() {
    await fetch("/api/logout", { method: "POST" });
    authed = false;
    messages = [];
    current = null;
  }

  async function open(m: Summary) {
    loading = true;
    loadImages = false;
    const r = await api(`/api/messages/${m.uid}`);
    if (r.ok) current = await r.json();
    loading = false;
  }

  // Remote content (images, fonts, etc.) is blocked unless the user opts in;
  // scripts and forms never run (sandbox without allow-scripts).
  function frameDoc(html: string, images: boolean): string {
    const csp = `default-src 'none'; style-src 'unsafe-inline'; img-src data:${images ? " https: http:" : ""}`;
    return `<meta http-equiv="Content-Security-Policy" content="${csp}"><base target="_blank">${html}`;
  }

  function keyToBytes(b64url: string): Uint8Array<ArrayBuffer> {
    const b64 = (b64url + "=".repeat((4 - (b64url.length % 4)) % 4)).replace(/-/g, "+").replace(/_/g, "/");
    return Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  }

  async function initPush() {
    // Push needs a secure context (HTTPS or localhost) plus service worker support.
    if (!window.isSecureContext || !("serviceWorker" in navigator) || !("PushManager" in window)) {
      pushState = "unsupported";
      return;
    }
    const reg = await navigator.serviceWorker.register("/sw.js");
    if (Notification.permission === "denied") {
      pushState = "denied";
      return;
    }
    pushState = (await reg.pushManager.getSubscription()) ? "on" : "off";
  }

  async function enablePush() {
    // requestPermission must run straight from the click for Firefox to allow the prompt.
    const perm = await Notification.requestPermission();
    if (perm !== "granted") {
      pushState = "denied";
      return;
    }
    const reg = await navigator.serviceWorker.ready;
    const { key } = await (await api("/api/push/key")).json();
    // A stale subscription (e.g. after the server's keys were reset) would make subscribe() throw.
    await (await reg.pushManager.getSubscription())?.unsubscribe();
    const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyToBytes(key) });
    const r = await api("/api/push/subscribe", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(sub),
    });
    pushState = r.ok ? "on" : "off";
  }

  async function disablePush() {
    const reg = await navigator.serviceWorker.ready;
    const sub = await reg.pushManager.getSubscription();
    if (sub) {
      await api("/api/push/unsubscribe", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ endpoint: sub.endpoint }),
      });
      await sub.unsubscribe();
    }
    pushState = "off";
  }

  let testResult = $state("");
  async function testPush() {
    testResult = "Sending…";
    const r = await api("/api/push/test", { method: "POST" });
    if (!r.ok) {
      testResult = `Request failed (${r.status})`;
      return;
    }
    const { sent, errors } = await r.json();
    testResult = errors.length ? `Sent ${sent}, failed: ${errors.join("; ")}` : sent ? `Sent ${sent}` : "No subscriptions saved on the server";
  }

  const fmt = (ts: number) =>
    ts ? new Date(ts * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" }) : "";

  onMount(async () => {
    const r = await fetch("/api/me");
    authed = r.ok;
    if (authed) {
      initPush();
      await refresh();
      setInterval(refresh, 30_000);
    }
  });
</script>

{#if authed === null}
  <p class="center">Loading…</p>
{:else if !authed}
  <form class="login" onsubmit={login}>
    <h1>Ravenmail</h1>
    <input type="password" placeholder="Password" bind:value={password} autocomplete="current-password" />
    <button type="submit">Sign in</button>
    {#if loginError}<p class="err">{loginError}</p>{/if}
  </form>
{:else}
  <div class="app">
    <aside>
      <header>
        <strong>Inbox</strong>
        <button class="link" onclick={logout}>Sign out</button>
      </header>
      <div class="push">
        {#if pushState === "off"}
          <button onclick={enablePush}>Enable notifications</button>
        {:else if pushState === "on"}
          <span>Notifications on</span>
          <button class="link" onclick={testPush}>Test</button>
          <button class="link" onclick={disablePush}>Turn off</button>
          {#if testResult}<span class="result">{testResult}</span>{/if}
        {:else if pushState === "denied"}
          <span>Notifications blocked in browser settings</span>
        {:else if pushState === "unsupported"}
          <span>Notifications need HTTPS</span>
        {/if}
      </div>
      <ul>
        {#each messages as m (m.uid)}
          <li>
            <button class:unread={!m.seen} class:active={current?.uid === m.uid} onclick={() => open(m)}>
              <span class="from">{m.from}</span>
              <span class="date">{fmt(m.date)}</span>
              <span class="subj">{m.subject}</span>
            </button>
          </li>
        {/each}
      </ul>
    </aside>
    <main>
      {#if loading}
        <p class="center">Loading…</p>
      {:else if current}
        <h2>{current.subject}</h2>
        <p class="meta">{current.from} · {fmt(current.date)}</p>
        {#if current.html}
          {#if !loadImages}
            <p class="notice">Remote images are blocked. <button class="link" onclick={() => (loadImages = true)}>Load images</button></p>
          {/if}
          <iframe title="Message" sandbox="allow-popups allow-popups-to-escape-sandbox" srcdoc={frameDoc(current.html, loadImages)}></iframe>
        {:else}
          <pre>{current.text ?? "(empty message)"}</pre>
        {/if}
      {:else}
        <p class="center">Select a message</p>
      {/if}
    </main>
  </div>
{/if}

<style>
  :global(body) { margin: 0; font: 15px system-ui, sans-serif; color: #1a1a1a; background: #fff; }
  @media (prefers-color-scheme: dark) { :global(body) { color: #e6e6e6; background: #16161a; } }
  .center { text-align: center; margin-top: 3rem; opacity: 0.6; }
  .login { max-width: 280px; margin: 20vh auto; display: flex; flex-direction: column; gap: 0.6rem; }
  .err { color: #d33; margin: 0; }
  input, button { font: inherit; padding: 0.5rem 0.7rem; }
  .app { display: grid; grid-template-columns: minmax(280px, 380px) 1fr; height: 100vh; }
  aside { border-right: 1px solid #8884; overflow-y: auto; }
  aside header { display: flex; justify-content: space-between; align-items: center; padding: 0.7rem 1rem; position: sticky; top: 0; background: inherit; border-bottom: 1px solid #8884; }
  .push { display: flex; gap: 0.7rem; align-items: center; padding: 0.5rem 1rem; font-size: 0.85em; border-bottom: 1px solid #8884; }
  .push { flex-wrap: wrap; }
  .result { flex-basis: 100%; word-break: break-word; opacity: 0.8; }
  .push:empty { display: none; }
  ul { list-style: none; margin: 0; padding: 0; }
  li button { all: unset; box-sizing: border-box; display: grid; grid-template-columns: 1fr auto; gap: 0.1rem 0.5rem; width: 100%; padding: 0.6rem 1rem; cursor: pointer; border-bottom: 1px solid #8882; }
  li button:hover, li button.active { background: #8882; }
  li button.unread .from, li button.unread .subj { font-weight: 700; }
  .from, .subj { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .date { font-size: 0.8em; opacity: 0.6; }
  .subj { grid-column: 1 / -1; opacity: 0.85; }
  main { display: flex; flex-direction: column; padding: 1rem 1.5rem; overflow: hidden; }
  h2 { margin: 0 0 0.2rem; }
  .meta { margin: 0 0 0.8rem; opacity: 0.65; }
  .notice { background: #8882; padding: 0.4rem 0.7rem; border-radius: 4px; margin: 0 0 0.6rem; }
  iframe { flex: 1; border: 1px solid #8884; background: #fff; border-radius: 4px; }
  pre { white-space: pre-wrap; font: inherit; overflow: auto; }
  .link { all: unset; color: #3b82f6; cursor: pointer; text-decoration: underline; }
  @media (max-width: 700px) { .app { grid-template-columns: 1fr; } main { display: none; } }
</style>
