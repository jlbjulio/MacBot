#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
compile_error!("MacBot supports Windows x64 PCs.");

mod api;
mod app;
mod audio;
mod bootstrap;
mod runtime;
mod settings;
mod setup;

use app::{CloseSettings, MacBot, NewConversation, OpenSettings};
use gpui_kit::*;
use std::{borrow::Cow, sync::Arc};

// The default asset bundle only carries the component icons; these are the extra Lucide ones MacBot draws.
gpui_kit::assets::icon_assets!(ExtraIcons, [AudioLines, Compass, Download, MessageCircle, Square, Volume2]);

struct AppAssets;
impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--verify-package") {
        let result = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|exe| bootstrap::verify_package(exe.parent().ok_or("Missing portable folder")?));
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    // A second launch on the same workspace would fight over its database, so it shows the open window and exits.
    let Some(_instance) = runtime::single_instance() else { return };
    let data = match runtime::data_directory() {
        Ok(data) => data,
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    };
    let runtime = Arc::new(runtime::Runtime::default());
    runtime::begin_startup(&runtime);
    let owned = runtime.clone();
    gpui_kit::application().with_assets(AppAssets).run(move |cx| {
        gpui_kit::init(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-,", OpenSettings, None),
            KeyBinding::new("ctrl-shift-o", NewConversation, None),
            KeyBinding::new("escape", CloseSettings, Some("MacBot")),
        ]);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(1380.), px(900.)), cx)),
            window_min_size: Some(size(px(900.), px(620.))),
            titlebar: Some(TitlebarOptions { title: Some("MacBot".into()), ..Default::default() }),
            ..Default::default()
        };
        let quit = owned.clone();
        cx.on_window_closed(move |cx, _| {
            if cx.windows().is_empty() {
                quit.shutdown();
                cx.quit();
            }
        })
        .detach();
        let shutdown = owned.clone();
        cx.on_app_quit(move |_| {
            shutdown.shutdown();
            async {}
        })
        .detach();
        let view_runtime = owned.clone();
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| MacBot::new(view_runtime, data, window, cx)))
            .expect("The MacBot window could not open.");
    });
    runtime.shutdown();
}
