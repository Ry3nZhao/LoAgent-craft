// LightCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-light/ui/index.js).
//
//   const ui = await import(`${api}/apps/craft-light/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-light", root, path, language });
//   await editor.open("/abs/path/photo.dng"); // imported into LightCraft's library
//   editor.dirty(); editor.focus(); editor.close();
//
// LightCraft's web app keeps its own library in the browser's storage, which is not the library
// the headless backend keeps on disk. While this editor is open, the backend sends the agent's
// commands and imports here (host interface 2, `loagent/ui.request`: `editor.command`,
// `editor.batch`, `editor.import`), so they act on the library the user sees; the rest of its
// tools keep using its own. The interface connects back to loagentd for that (`connectBack`)
// and takes no tool calls itself. This module does what LightCraft's index.html does, from the
// package's URL:
// - the wasm is compiled once into `globalThis.lightcraftModule` (its 4 render workers
//   instantiate it), `globalThis.lightcraft = { command }`, then `start(chineseFont)`;
// - the render workers LightCraft starts ("./worker.js", resolved against the page, which must
//   be same-origin) are started from a same-origin blob: loading this package's worker.js
//   (LoAgent's CSP allows `worker-src blob:` for this);
// - LightCraft looks its canvas up by the id `lightcraft_canvas`, cannot be stopped, and allows
//   one copy per page (a second waits on a lock and covers the page). So it starts once, on the
//   first canvas, and later mounts move that canvas into the window's place; `close` takes it
//   out of the page but LightCraft keeps running until the window reloads;
// - LightCraft sets the page's title: the window's title is put back.
import init, { start, command } from "./craft_light_web.js";

const here = (name) => new URL(`./${name}`, import.meta.url).href;
let started;
let canvasOfApp;

// A same-origin module worker that loads `url` (WebKit refuses a static import of another
// origin's module in a blob: worker, a dynamic one works); messages that arrive before it has
// loaded are handed to the handler it installs.
function workerBlob(url) {
  const source = `const queued = []; self.onmessage = (e) => queued.push(e);
import(${JSON.stringify(url)}).then(
  () => { for (const e of queued) self.onmessage?.(e); },
  (err) => setTimeout(() => { throw err; }));`;
  return URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
}

function redirectWorkers() {
  const Original = globalThis.Worker;
  if (!Original || Original.__loagentLight) return;
  const pageWorker = new URL("./worker.js", location.href).href;
  function Redirected(url, options) {
    const href = new URL(String(url), location.href).href;
    // LightCraft's render workers: module workers named `lightcraft-render-<n>` (EffectCraft's
    // are `effectcraft…`; older LightCraft left them unnamed).
    const name = String(options?.name ?? "");
    if (href === pageWorker && options?.type === "module" && (name === "" || name.startsWith("lightcraft"))) {
      return new Original(workerBlob(here("worker.js")), options);
    }
    return new Original(url, options);
  }
  Redirected.prototype = Original.prototype;
  Redirected.__loagentLight = true;
  globalThis.Worker = Redirected;
}

function keepTitle() {
  const title = document.title;
  new MutationObserver(() => {
    if (document.title !== title) document.title = title;
  }).observe(document.head ?? document.documentElement, { childList: true, characterData: true, subtree: true });
}

// LoAgent's language names → LightCraft's language commands.
const LANGUAGES = {
  "zh-hans": "simplifiedChinese", "zh-cn": "simplifiedChinese", "zh-hant": "traditionalChinese",
  "zh-tw": "traditionalChinese", en: "english", ja: "japanese", de: "german", fr: "french",
  es: "spanish", it: "italian", pt: "portuguese", ru: "russian", uk: "ukrainian", pl: "polish",
  cs: "czech", fi: "finnish", sv: "swedish", vi: "vietnamese", id: "indonesian", ka: "georgian",
};

// Resolves once LightCraft's app is up (`start` returns before it is): its commands answer.
async function running() {
  for (let i = 0; i < 100; i++) {
    try {
      await command("library.info", "{}");
      return;
    } catch (_) {
      await new Promise((r) => setTimeout(r, 200));
    }
  }
}

async function launch(canvas, options) {
  const url = here("craft_light_web_bg.wasm");
  const module = await WebAssembly.compileStreaming(fetch(url)).catch(async () =>
    WebAssembly.compile(await (await fetch(url)).arrayBuffer()));
  globalThis.lightcraftModule = module;
  redirectWorkers();
  keepTitle();
  await init({ module_or_path: module });
  globalThis.lightcraft = { command };
  canvas.id = "lightcraft_canvas";
  canvasOfApp = canvas;
  // The window's Chinese font, when it gave one (LightCraft draws without it through the system's).
  let font = new Uint8Array();
  const fontUrl = (options.fonts ?? [])[0];
  if (fontUrl) {
    font = await fetch(fontUrl).then(async (r) => (r.ok ? new Uint8Array(await r.arrayBuffer()) : font)).catch(() => font);
  }
  start(font);
  await running();
  // LightCraft follows the browser's languages; LoAgent's choice wins.
  const language = LANGUAGES[String(options.language ?? "").toLowerCase()];
  if (language) {
    try {
      await command(`app.language.${language}`, "{}");
    } catch (e) {
      console.warn(`LightCraft: language ${language}: ${e}`);
    }
  }
  // Its drop handling starts with the first frames.
  await new Promise((r) => setTimeout(r, 500));
}

// Imports a workspace file into LightCraft's library: read through loagentd, then dropped on
// the canvas as the user would drop it.
async function importFile(options, path) {
  const r = await fetch(`${options.api}/api/files/raw?path=${encodeURIComponent(path)}`, {
    headers: { Authorization: `Bearer ${options.token}` },
  });
  if (!r.ok) throw new Error(`${path}: ${r.status} ${await r.text()}`);
  const file = new File([await r.blob()], path.split("/").pop());
  const dt = new DataTransfer();
  dt.items.add(file);
  const rect = canvasOfApp.getBoundingClientRect();
  const at = { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, bubbles: true, cancelable: true, dataTransfer: dt };
  canvasOfApp.dispatchEvent(new DragEvent("dragenter", at));
  canvasOfApp.dispatchEvent(new DragEvent("dragover", at));
  canvasOfApp.dispatchEvent(new DragEvent("drop", at));
}

// The answer to one of LightCraft's commands: its JSON, parsed.
async function run(id, params) {
  const out = await command(id, JSON.stringify(params ?? {}));
  try {
    return typeof out === "string" ? JSON.parse(out) : out;
  } catch {
    return out;
  }
}

// What the backend asks of this editor.
const METHODS = {
  "editor.command": async (p, options) => run(p.id, p.params),
  // As the backend's `command_batch`: steps in order, stopping at the first failure unless told not to.
  "editor.batch": async (p) => {
    const results = [];
    let completed = 0;
    let failed = 0;
    for (const step of p.steps ?? []) {
      try {
        results.push({ ok: true, result: await run(step.id, step.params) });
        completed++;
      } catch (e) {
        results.push({ ok: false, error: String(e?.message ?? e) });
        failed++;
        if (p.stop_on_error !== false) break;
      }
    }
    return { completed, failed, results };
  },
  // Workspace files into the library the user sees, as a drop would bring them.
  "editor.import": async (p, options) => {
    const imported = [];
    for (const path of p.paths ?? []) {
      const abs = path.startsWith("/") ? path : `${options.root.replace(/\/$/, "")}/${path}`;
      await importFile(options, abs);
      imported.push(abs);
    }
    return { imported, note: "imported into the library of the LightCraft editor open in LoAgent" };
  },
};

// The connection back to loagentd (S2-8's WebSocket): MCP's handshake without tools, then the
// backend's requests. Reconnects when loagentd goes away, until `close`.
function connectBack(options) {
  let socket = null;
  let closed = false;
  const reply = (msg) => socket?.readyState === 1 && socket.send(JSON.stringify({ jsonrpc: "2.0", ...msg }));
  const open = () => {
    const ws = options.api.replace(/^http/, "ws");
    const q = `root=${encodeURIComponent(options.root)}&token=${encodeURIComponent(options.token)}`;
    socket = new WebSocket(`${ws}/api/apps/${options.app}/ui/connect?${q}`);
    socket.onmessage = async (event) => {
      let msg;
      try {
        msg = JSON.parse(event.data);
      } catch {
        return;
      }
      if (msg.id === undefined || msg.id === null || !msg.method) return;
      if (msg.method === "initialize") {
        reply({ id: msg.id, result: { protocolVersion: msg.params?.protocolVersion ?? "2025-06-18", capabilities: {}, serverInfo: { name: "craft-light-ui", version: "1" } } });
      } else if (msg.method === "ping") {
        reply({ id: msg.id, result: {} });
      } else if (METHODS[msg.method]) {
        try {
          reply({ id: msg.id, result: await METHODS[msg.method](msg.params ?? {}, options) });
        } catch (e) {
          reply({ id: msg.id, error: { code: -32000, message: String(e?.message ?? e) } });
        }
      } else {
        reply({ id: msg.id, error: { code: -32601, message: `no method ${msg.method}` } });
      }
    };
    socket.onclose = () => {
      if (!closed) setTimeout(open, 2000);
    };
  };
  open();
  return () => {
    closed = true;
    socket?.close();
  };
}

export async function mount(canvas, options) {
  if (!started) {
    started = launch(canvas, options);
  } else {
    await started;
    canvas.replaceWith(canvasOfApp);
  }
  await started;
  if (options.path) await importFile(options, options.path);
  const disconnect = connectBack(options);
  return {
    open: (path) => importFile(options, path),
    // Edits are saved in LightCraft's library as they happen.
    dirty: () => false,
    // The agent's commands reach this editor through its backend, whichever tab is in front.
    focus: () => {},
    // Its library is not files of the workspace: nothing to open again.
    changed: () => {},
    close: () => {
      disconnect();
      canvasOfApp?.remove();
    },
  };
}
