// EffectCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-effect/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-effect/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-effect", root, path });
//   await editor.open("/abs/path/other.ecproj");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();
//
// EffectCraft renders viewer frames and Render Queue jobs in Web Workers, each instantiating
// the same wasm, and plays sound through an AudioWorklet. It resolves both scripts against the
// page (tauri://localhost/worker.js, …/audio-worklet.js), where they do not exist, and a worker
// can only be started from the page's own origin. So, as long as the module is loaded:
// - `globalThis.effectcraftModule` holds the compiled wasm (the workers get it in their first
//   message instead of fetching it);
// - a worker EffectCraft starts (named `effectcraft-…`) is started from a same-origin blob: that
//   loads this package's worker.js (LoAgent's CSP allows `worker-src blob:` for this);
// - EffectCraft's worklet URL is pointed at this package's copy.
import init, { mount as mountWasm } from "./craft_effect_web.js";

const here = (name) => new URL(`./${name}`, import.meta.url).href;
let loading;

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
  if (!Original || Original.__loagentEffect) return;
  const pageWorker = new URL("worker.js", location.href).href;
  function Redirected(url, options) {
    const href = new URL(String(url), location.href).href;
    if (href === pageWorker && String(options?.name ?? "").startsWith("effectcraft")) {
      return new Original(workerBlob(here("worker.js")), options);
    }
    return new Original(url, options);
  }
  Redirected.prototype = Original.prototype;
  Redirected.__loagentEffect = true;
  globalThis.Worker = Redirected;
}

function redirectWorklet() {
  const proto = globalThis.AudioWorklet?.prototype;
  if (!proto || proto.addModule.__loagentEffect) return;
  const original = proto.addModule;
  const pageWorklet = new URL("audio-worklet.js", location.href).href;
  function patched(url, ...rest) {
    return original.call(this, String(url) === pageWorklet ? here("audio-worklet.js") : url, ...rest);
  }
  patched.__loagentEffect = true;
  proto.addModule = patched;
}

async function load() {
  const url = here("craft_effect_web_bg.wasm");
  const module = await WebAssembly.compileStreaming(fetch(url)).catch(async () =>
    WebAssembly.compile(await (await fetch(url)).arrayBuffer()));
  globalThis.effectcraftModule = module;
  redirectWorkers();
  redirectWorklet();
  await init({ module_or_path: module });
}

export async function mount(canvas, options) {
  loading ??= load();
  await loading;
  const editor = await mountWasm(canvas, options);
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
