// PdfCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-pdf/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-pdf/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-pdf", root, path });
//   await editor.open("/abs/path/other.pdf");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // (nothing: the agent's calls go to the backend, which keeps this editor in
//                   // step through loagentd: it saves first and reopens what the tools changed)
//   editor.close();
//
// No font is passed: PdfCraft has no way to take one; its interface draws the glyphs its fonts
// lack with the browser's (eframe), and documents bring their own.
import init, { mount as mountWasm } from "./craft_pdf_web.js";

let loading;

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_pdf_web_bg.wasm", import.meta.url) });
  await loading;
  const editor = await mountWasm(canvas, options);
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => {},
    // The backend reopens what its tools change; a change from elsewhere reopens the tab here
    // when it has no unsaved edits.
    changed: (paths) => editor.changed(paths),
    close: () => editor.destroy(),
  };
}
