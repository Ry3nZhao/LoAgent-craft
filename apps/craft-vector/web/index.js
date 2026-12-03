// VectorCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-vector/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-vector/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-vector", root, path });
//   await editor.open("/abs/path/other.svg");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front (VectorCraft's interface takes no agent calls: the backend does, and
//                   // keeps this editor in step through loagentd: saves first, reopens what changed)
//   editor.close();
import init, { mount as mountWasm } from "./craft_vector_web.js";

let loading;

// VectorCraft's web build has no Chinese face for document text; the package carries one, added
// before the first frame (design v3 S2-7).
// The font comes from the runtime package craft-runtime, shared by the Craft apps (S3-3).
const FONTS = [new URL("/runtimes/craft-runtime/fonts/NotoSansCJKsc-Regular.otf", import.meta.url).href];

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_vector_web_bg.wasm", import.meta.url) });
  await loading;
  const editor = await mountWasm(canvas, { ...options, fonts: [...FONTS, ...(options.fonts ?? [])] });
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    // A change from elsewhere reopens the document here when it has no unsaved changes.
    changed: (paths) => editor.changed(paths),
    close: () => editor.destroy(),
  };
}
