//! COSMIC Viewer on GPUI.

mod actions;
mod app;
mod edit;
mod localize;
mod system;
mod view;
mod viewport;

use std::path::PathBuf;
use std::sync::Arc;

use cosmic_config::CosmicConfigEntry;
use cosmic_gpui::{CosmicTheme, Mode};
use gpui::{
    App, AppContext, Bounds, Entity, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions, px, size,
};
use viewer_config::{AppTheme, ViewerConfig};

const APP_ID: &str = "com.system76.CosmicViewer";

pub fn theme_mode(theme: AppTheme) -> Mode {
    match theme {
        AppTheme::Dark => Mode::Dark,
        AppTheme::Light => Mode::Light,
        AppTheme::System => Mode::System,
    }
}

/// The file or folder asked for, or the Pictures folder.
fn start_path() -> PathBuf {
    let asked = std::env::args_os().nth(1).map(PathBuf::from);
    let path = asked.unwrap_or_else(|| {
        dirs::picture_dir()
            .filter(|dir| dir.is_dir())
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    });
    std::path::absolute(&path).unwrap_or(path)
}

fn watch_config(viewer: &Entity<app::Viewer>, cx: &mut App) {
    use futures::StreamExt;
    let (changed, mut changes) = futures::channel::mpsc::unbounded();
    let watcher = viewer_config::config().ok().and_then(|config| {
        config
            .watch(move |_, _| {
                let _ = changed.unbounded_send(());
            })
            .ok()
    });
    let viewer = viewer.downgrade();
    cx.spawn(async move |cx| {
        let _watcher = watcher;
        while changes.next().await.is_some() {
            if viewer
                .update(cx, |viewer, cx| viewer.reload_config(cx))
                .is_err()
            {
                return;
            }
        }
    })
    .detach();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn"))
        .format_timestamp_millis()
        .init();
    let start = start_path();
    let runtime = Arc::new(tokio::runtime::Runtime::new()?);
    let config_handler = viewer_config::config()
        .inspect_err(|error| log::error!("failed to open the settings: {error}"))
        .ok();
    let config = config_handler
        .as_ref()
        .map_or_else(ViewerConfig::default, |handler| {
            ViewerConfig::get_entry(handler).unwrap_or_else(|(_, config)| config)
        });

    gpui_platform::application().run(move |cx: &mut App| {
        CosmicTheme::set_mode(theme_mode(config.app_theme), cx);
        CosmicTheme::follow_changes(cx);
        actions::bind_keys(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1024.0), px(768.0)),
                cx,
            ))),
            window_min_size: Some(size(px(360.0), px(300.0))),
            app_id: Some(APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some(fl!("app-name").into()),
                ..Default::default()
            }),
            window_decorations: Some(WindowDecorations::Client),
            ..Default::default()
        };
        let opened = cx.open_window(options, move |window, cx| {
            let viewer = cx.new(|cx| app::Viewer::new(runtime, config_handler, config, start, cx));
            watch_config(&viewer, cx);
            // Closing with unsaved edits asks first.
            let kept = viewer.clone();
            window.on_window_should_close(cx, move |_, cx| {
                kept.update(cx, |viewer, cx| {
                    if viewer.history.is_dirty() {
                        viewer.dialog = Some(app::Dialog::Unsaved(app::Leave::Close));
                        cx.notify();
                        false
                    } else {
                        true
                    }
                })
            });
            viewer
        });
        cx.spawn(async move |cx| {
            if let Err(error) = opened.await {
                log::error!("failed to open the window: {error:#}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
    Ok(())
}
