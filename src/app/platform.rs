//! What differs between the desktop and the browser: running background
//! work, picking files and writing files.

use std::future::Future;

use crate::import::InputFile;

/// Where a saved file goes.
#[derive(Clone, Debug)]
pub enum SaveTarget {
    #[cfg(not(target_arch = "wasm32"))]
    File(std::path::PathBuf),
    #[cfg(not(target_arch = "wasm32"))]
    Folder(std::path::PathBuf),
    /// A browser download with this file name.
    #[cfg(target_arch = "wasm32")]
    Download(String),
}

impl SaveTarget {
    /// Where it is, in full.
    pub fn location(&self) -> String {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) | Self::Folder(path) => path.display().to_string(),
            #[cfg(target_arch = "wasm32")]
            Self::Download(name) => name.clone(),
        }
    }

    pub fn display_name(&self) -> String {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::File(path) | Self::Folder(path) => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            #[cfg(target_arch = "wasm32")]
            Self::Download(name) => name.clone(),
        }
    }
}

// ----------------------------------------------------------------------------
// Desktop

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use super::{Future, InputFile, SaveTarget};

    /// Run a future to completion on a background thread.
    pub fn set_title(ctx: &egui::Context, title: &str) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.to_owned()));
    }

    /// Closing the window is handled by the app itself.
    pub fn warn_before_leaving(_unsaved: bool) {}

    pub fn spawn(future: impl Future<Output = ()> + Send + 'static) {
        std::thread::spawn(move || pollster::block_on(future));
    }

    /// Ask for files to open. The dialog is created right away (some
    /// platforms insist on the main thread), the files are read when awaited.
    pub fn pick_files(
        filter_name: &str,
        extensions: &[&str],
    ) -> impl Future<Output = Vec<InputFile>> + Send + 'static {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(filter_name, extensions)
            .add_filter("All files", &["*"])
            .pick_files();
        async move {
            let mut files = Vec::new();
            for handle in dialog.await.unwrap_or_default() {
                files.push(InputFile {
                    name: handle.file_name(),
                    path: Some(handle.path().to_path_buf()),
                    bytes: handle.read().await,
                });
            }
            files
        }
    }

    pub type SaveFuture = std::pin::Pin<Box<dyn Future<Output = Option<SaveTarget>> + Send>>;

    pub fn pick_save_file(default_name: &str, filter_name: &str, extension: &str) -> SaveFuture {
        let dialog = rfd::AsyncFileDialog::new()
            .add_filter(filter_name, &[extension])
            .set_file_name(format!("{default_name}.{extension}"))
            .save_file();
        let extension = extension.to_owned();
        Box::pin(async move {
            let mut path = dialog.await?.path().to_path_buf();
            if path.extension().is_none() {
                path.set_extension(extension);
            }
            Some(SaveTarget::File(path))
        })
    }

    /// Ask for the folder a set of files is written into.
    pub fn pick_save_folder(_default_name: &str) -> SaveFuture {
        let dialog = rfd::AsyncFileDialog::new()
            .set_title("Choose a folder to export into")
            .pick_folder();
        Box::pin(async move { Some(SaveTarget::Folder(dialog.await?.path().to_path_buf())) })
    }

    pub async fn write_file(target: &SaveTarget, bytes: Vec<u8>) -> Result<(), String> {
        match target {
            SaveTarget::File(path) => {
                // Write to a temporary file first, so a failure cannot
                // destroy the file being replaced.
                let mut temp = path.clone().into_os_string();
                temp.push(".tmp");
                std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
                std::fs::rename(&temp, path).map_err(|e| {
                    let _ignored = std::fs::remove_file(&temp);
                    e.to_string()
                })
            }
            SaveTarget::Folder(_) => Err("expected a file, not a folder".to_owned()),
        }
    }

    pub async fn write_files(
        target: &SaveTarget,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        let SaveTarget::Folder(folder) = target else {
            return Err("expected a folder".to_owned());
        };
        for (name, bytes) in files {
            let path = folder.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    }

    /// Run `work` for every index below `count`, on all cores.
    pub async fn for_each_parallel(count: usize, work: impl Fn(usize) + Sync) {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        std::thread::scope(|scope| {
            for _ in 0..threads.min(count) {
                scope.spawn(|| {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if index >= count {
                            break;
                        }
                        work(index);
                    }
                });
            }
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use native::*;

// ----------------------------------------------------------------------------
// Browser

#[cfg(target_arch = "wasm32")]
mod web {
    use super::{Future, InputFile, SaveTarget};
    use wasm_bindgen::JsCast as _;
    use wasm_bindgen::JsValue;
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen_futures::JsFuture;

    pub fn set_title(_ctx: &egui::Context, title: &str) {
        if let Some(document) = web_sys::window().and_then(|window| window.document()) {
            document.set_title(title);
        }
    }

    /// Have the browser ask before the tab is closed with unsaved changes.
    pub fn warn_before_leaving(unsaved: bool) {
        let Some(window) = web_sys::window() else {
            return;
        };
        let handler = if unsaved {
            js_sys::Function::new_with_args("event", "event.preventDefault(); return '';").into()
        } else {
            wasm_bindgen::JsValue::NULL
        };
        // Nothing to do about it if the browser refuses.
        let _ignored = js_sys::Reflect::set(&window, &"onbeforeunload".into(), &handler);
    }

    pub fn spawn(future: impl Future<Output = ()> + 'static) {
        wasm_bindgen_futures::spawn_local(future);
    }

    fn js_error(value: JsValue) -> String {
        value.as_string().unwrap_or_else(|| format!("{value:?}"))
    }

    /// Give the browser a chance to repaint and handle input.
    pub async fn yield_now() {
        let promise = js_sys::Promise::new(&mut |resolve, _reject| {
            if let Some(window) = web_sys::window() {
                let _ignored = window.set_timeout_with_callback(&resolve);
            }
        });
        let _ignored = JsFuture::from(promise).await;
    }

    /// Open the browser's file picker. Must be called shortly after a click,
    /// or the browser refuses to show it.
    pub fn pick_files(
        _filter_name: &str,
        extensions: &[&str],
    ) -> impl Future<Output = Vec<InputFile>> + 'static {
        let accept = extensions
            .iter()
            .map(|e| format!(".{e}"))
            .collect::<Vec<_>>()
            .join(",");
        async move { pick(&accept).await.unwrap_or_default() }
    }

    async fn pick(accept: &str) -> Result<Vec<InputFile>, JsValue> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or(JsValue::NULL)?;
        let input: web_sys::HtmlInputElement = document.create_element("input")?.dyn_into()?;
        input.set_type("file");
        input.set_multiple(true);
        input.set_accept(accept);

        let promise = js_sys::Promise::new(&mut |resolve, _reject| {
            for event in ["change", "cancel"] {
                let resolve = resolve.clone();
                let callback = Closure::once_into_js(move || {
                    let _ignored = resolve.call0(&JsValue::NULL);
                });
                let _ignored =
                    input.add_event_listener_with_callback(event, callback.unchecked_ref());
            }
        });
        input.click();
        JsFuture::from(promise).await?;

        let mut files = Vec::new();
        if let Some(list) = input.files() {
            for index in 0..list.length() {
                let Some(file) = list.get(index) else {
                    continue;
                };
                let buffer = JsFuture::from(file.array_buffer()).await?;
                files.push(InputFile {
                    name: file.name(),
                    path: None,
                    bytes: js_sys::Uint8Array::new(&buffer).to_vec(),
                });
            }
        }
        Ok(files)
    }

    pub type SaveFuture = std::pin::Pin<Box<dyn Future<Output = Option<SaveTarget>>>>;

    pub fn pick_save_file(default_name: &str, _filter_name: &str, extension: &str) -> SaveFuture {
        let name = format!("{default_name}.{extension}");
        Box::pin(async move { Some(SaveTarget::Download(name)) })
    }

    /// In the browser a set of files is downloaded as one zip archive.
    pub fn pick_save_folder(default_name: &str) -> SaveFuture {
        let name = format!("{default_name}.zip");
        Box::pin(async move { Some(SaveTarget::Download(name)) })
    }

    pub async fn write_file(target: &SaveTarget, bytes: Vec<u8>) -> Result<(), String> {
        let SaveTarget::Download(name) = target;
        download(name, &bytes).map_err(js_error)
    }

    pub async fn write_files(
        target: &SaveTarget,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        let bytes = crate::import::zip_files(&files)?;
        write_file(target, bytes).await
    }

    fn download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .ok_or(JsValue::NULL)?;
        let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
        let options = web_sys::BlobPropertyBag::new();
        options.set_type("application/octet-stream");
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &options)?;
        let url = web_sys::Url::create_object_url_with_blob(&blob)?;
        let anchor: web_sys::HtmlAnchorElement = document.create_element("a")?.dyn_into()?;
        anchor.set_href(&url);
        anchor.set_download(name);
        anchor.click();
        web_sys::Url::revoke_object_url(&url)
    }

    /// Run `work` for every index below `count`, pausing regularly so the
    /// page stays responsive (there are no threads here).
    pub async fn for_each_parallel(count: usize, work: impl Fn(usize)) {
        let mut last_pause = js_sys::Date::now();
        for index in 0..count {
            work(index);
            if js_sys::Date::now() - last_pause > 40.0 {
                yield_now().await;
                last_pause = js_sys::Date::now();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use web::*;
