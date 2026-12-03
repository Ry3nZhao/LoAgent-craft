//! A picture of the editor as PNG, encoded by the browser (a canvas's `toDataURL`): what an
//! interface answers the agent's `screenshot` with when it captures the frame itself.

use wasm_bindgen::{Clamped, JsCast as _};
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement, ImageData};

fn js(e: wasm_bindgen::JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

/// `rgba` (unpremultiplied, rows top to bottom) of a `width` × `height` picture as PNG, in
/// base64.
pub fn encode_base64(width: u32, height: u32, rgba: &[u8]) -> Result<String, String> {
    let document = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no document")?;
    let canvas: HtmlCanvasElement = document
        .create_element("canvas")
        .map_err(js)?
        .dyn_into()
        .map_err(|_| "not a canvas")?;
    canvas.set_width(width);
    canvas.set_height(height);
    let context: CanvasRenderingContext2d = canvas
        .get_context("2d")
        .map_err(js)?
        .ok_or("no 2d context")?
        .dyn_into()
        .map_err(|_| "not a 2d context")?;
    let image =
        ImageData::new_with_u8_clamped_array_and_sh(Clamped(rgba), width, height).map_err(js)?;
    context.put_image_data(&image, 0.0, 0.0).map_err(js)?;
    let url = canvas.to_data_url_with_type("image/png").map_err(js)?;
    url.strip_prefix("data:image/png;base64,")
        .map(str::to_owned)
        .ok_or_else(|| "the browser did not encode a PNG".to_owned())
}
