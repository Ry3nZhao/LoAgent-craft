// GridCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-grid/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-grid/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-grid", root, path });
//   await editor.open("/abs/path/other.xlsx");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();
//
// No font is passed: GridCraft draws cells with egui, whose missing glyphs (Chinese) eframe
// draws with the browser's fonts.
import init, { mount as mountWasm } from "./craft_grid_web.js";

let loading;

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_grid_web_bg.wasm", import.meta.url) });
  await loading;
  const editor = await mountWasm(canvas, options);
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
