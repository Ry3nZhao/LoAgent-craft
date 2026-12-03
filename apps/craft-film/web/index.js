// FilmCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-film/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-film/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-film", root, path });
//   await editor.open("/abs/path/other.fcproj");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();
import init, { mount as mountWasm } from "./craft_film_web.js";

let loading;

// FilmCraft loads its audio worklet as "audio-worklet.js", relative to the page: in LoAgent's
// window that is tauri://localhost/audio-worklet.js, which does not exist (no sound, playback on
// the wall clock). While the editor starts, the first such load is pointed at the copy next to
// this module; anything else (another app's worklet) is left alone.
function redirectWorklet() {
  const proto = globalThis.AudioWorklet?.prototype;
  if (!proto) return () => {};
  const original = proto.addModule;
  const here = new URL("./audio-worklet.js", import.meta.url).href;
  const restore = () => {
    if (proto.addModule === patched) proto.addModule = original;
  };
  function patched(url, ...rest) {
    if (url === "audio-worklet.js") {
      restore();
      return original.call(this, here, ...rest);
    }
    return original.call(this, url, ...rest);
  }
  proto.addModule = patched;
  return restore;
}

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_film_web_bg.wasm", import.meta.url) });
  await loading;
  const restore = redirectWorklet();
  let editor;
  try {
    editor = await mountWasm(canvas, options);
  } finally {
    // The worklet is loaded in a task the editor starts; leave the redirect a moment for it.
    setTimeout(restore, 5000);
  }
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
