// SoundCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-sound/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-sound/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-sound", root, path });
//   await editor.open("/abs/path/other.scraft");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();

// SoundCraft plays through WebAudio (cpal), which makes its AudioContext when the editor starts,
// before any user gesture: where the page may not play sound unasked, the context stays
// suspended, nothing is heard and the transport clock never moves. Its web build wraps the
// page's AudioContext to resume it on the first gesture. Here the wrapper is only in place while
// the module loads (wasm-bindgen's glue keeps the constructor it finds then), so the rest of
// LoAgent's window and other apps keep the browser's own; the contexts resume on a gesture on
// the editor's canvas.
const contexts = [];
let loading;

async function load() {
  const Original = globalThis.AudioContext ?? globalThis.webkitAudioContext;
  if (Original) {
    function Wrapped(options) {
      const context = new Original(options);
      contexts.push(context);
      return context;
    }
    Wrapped.prototype = Original.prototype;
    globalThis.AudioContext = Wrapped;
  }
  try {
    const glue = await import("./craft_sound_web.js");
    await glue.default({ module_or_path: new URL("./craft_sound_web_bg.wasm", import.meta.url) });
    return glue;
  } finally {
    if (Original) globalThis.AudioContext = Original;
  }
}

function resume() {
  for (const c of contexts) if (c.state === "suspended") c.resume().catch(() => {});
}

export async function mount(canvas, options) {
  loading ??= load();
  const glue = await loading;
  const editor = await glue.mount(canvas, options);
  for (const type of ["pointerdown", "keydown", "touchstart"]) {
    canvas.addEventListener(type, resume, { capture: true });
  }
  resume();
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
