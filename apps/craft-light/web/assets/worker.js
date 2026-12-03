// LightCraft's render worker, from storytold/lightcraft at 10b363c536e9966c9cfe870a9922748d1e959f57 (apps/lightcraft-web/worker.js),
// MIT OR Apache-2.0; only the module it imports is renamed (LoAgent's interface wasm, which
// carries lightcraft-web's entry points).
// LightCraft render worker: a second instance of the app's wasm module that renders jobs posted
// by the page (see apps/lightcraft-web/src/workers.rs). The first message carries the compiled
// WebAssembly.Module and the storage backend kind; the module then takes over `onmessage`.
import init, { worker_main } from "./craft_light_web.js";

self.onmessage = async (e) => {
  self.onmessage = null;
  try {
    await init({ module_or_path: e.data.module });
    worker_main(e.data.store);
  } catch (err) {
    // surfaces as the Worker's `error` event on the page, which falls back to inline rendering
    setTimeout(() => { throw err; });
  }
};
