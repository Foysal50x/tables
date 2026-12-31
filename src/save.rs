//! Saves a file made from a table: where a person picks on the Mac, as a download in the browser.

use rune::Tx;

#[cfg(not(target_arch = "wasm32"))]
use crate::app::App;
use crate::ui;

pub struct File {
    /// The title of the dialog that asks where.
    #[cfg_attr(target_arch = "wasm32", expect(dead_code))]
    pub title: &'static str,
    pub name: String,
    /// The media type a browser saves it as.
    #[cfg_attr(not(target_arch = "wasm32"), expect(dead_code))]
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

/// Calls `done` once the file is saved.
#[cfg(not(target_arch = "wasm32"))]
pub fn save(file: File, done: impl FnOnce() + 'static, tx: &mut Tx) {
    let options = rune::FileDialogOptions {
        title: file.title.into(),
        file_name: Some(file.name),
        ..Default::default()
    };
    tx.save_file(options, move |_: &mut App, picked, _| {
        let Ok(Some(path)) = picked else { return };
        match std::fs::write(&path, file.bytes) {
            Ok(()) => done(),
            Err(e) => ui::tell("Couldn’t export.", &e.to_string()),
        }
    });
}

#[cfg(target_arch = "wasm32")]
pub fn save(file: File, done: impl FnOnce() + 'static, _: &mut Tx) {
    match browser::download(&file) {
        Ok(()) => done(),
        Err(_) => ui::tell("Couldn’t export.", "The browser didn’t save the file."),
    }
}

#[cfg(target_arch = "wasm32")]
mod browser {
    use js_sys::wasm_bindgen::{JsCast, JsValue};
    use js_sys::{Array, Function, Object, Reflect, Uint8Array};

    use super::File;

    fn call(on: &JsValue, name: &str, args: &[&JsValue]) -> Result<JsValue, JsValue> {
        let f: Function = Reflect::get(on, &name.into())?.dyn_into()?;
        f.apply(on, &args.iter().copied().collect::<Array>())
    }

    /// Has the browser download it.
    pub fn download(file: &File) -> Result<(), JsValue> {
        let global = js_sys::global();
        let get = |name: &str| Reflect::get(&global, &name.into());
        let options = Object::new();
        Reflect::set(&options, &"type".into(), &file.kind.into())?;
        let parts = Array::of1(&Uint8Array::from(file.bytes.as_slice()));
        let blob: Function = get("Blob")?.dyn_into()?;
        let blob = Reflect::construct(&blob, &Array::of2(&parts, &options))?;
        let urls = get("URL")?;
        let url = call(&urls, "createObjectURL", &[&blob])?;
        let link = call(&get("document")?, "createElement", &[&"a".into()])?;
        Reflect::set(&link, &"href".into(), &url)?;
        Reflect::set(&link, &"download".into(), &file.name.as_str().into())?;
        call(&link, "click", &[])?;
        call(&urls, "revokeObjectURL", &[&url])?;
        Ok(())
    }
}
