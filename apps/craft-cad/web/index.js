// CADCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-cad/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-cad/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-cad", root, path });
//   await editor.open("/abs/path/other.dxf");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();
import init, { mount as mountWasm } from "./craft_cad_web.js";

let loading;

// CADCraft's web build has no Chinese face for drawing text (TEXT, MTEXT, dimensions); the
// package carries one, registered as the fallback font (design v3 S2-7).
// The font comes from the runtime package craft-runtime, shared by the Craft apps (S3-3).
const FONTS = [new URL("/runtimes/craft-runtime/fonts/NotoSansCJKsc-Regular.otf", import.meta.url).href];

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_cad_web_bg.wasm", import.meta.url) });
  await loading;
  const editor = await mountWasm(canvas, { ...options, fonts: [...FONTS, ...(options.fonts ?? [])] });
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
