// DeckCraft's interface module, imported by LoAgent's window from loagentd
// (/apps/craft-deck/ui/index.js). It loads the wasm once, then mounts the editor on a canvas.
//
//   const ui = await import(`${api}/apps/craft-deck/ui/index.js`);
//   const editor = await ui.mount(canvas, { api, token, app: "craft-deck", root, path });
//   await editor.open("/abs/path/other.pptx");
//   editor.dirty(); // unsaved changes?
//   editor.focus(); // in front: the agent's calls come here
//   editor.close();
import init, { mount as mountWasm } from "./craft_deck_web.js";

let loading;

// DeckCraft's web build carries no Simplified Chinese face (only Inter and the Japanese
// BIZ UDPGothic); the package carries one (design v3 S2-7).
// The font comes from the runtime package craft-runtime, shared by the Craft apps (S3-3).
const FONTS = [new URL("/runtimes/craft-runtime/fonts/NotoSansCJKsc-Regular.otf", import.meta.url).href];

export async function mount(canvas, options) {
  loading ??= init({ module_or_path: new URL("./craft_deck_web_bg.wasm", import.meta.url) });
  await loading;
  const editor = await mountWasm(canvas, { ...options, fonts: [...FONTS, ...(options.fonts ?? [])] });
  return {
    open: (path) => editor.open(path),
    dirty: () => editor.dirty(),
    focus: () => editor.focus(),
    close: () => editor.destroy(),
  };
}
