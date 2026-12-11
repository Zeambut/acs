#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

mod assets;
mod theme;
mod workspace;

use std::sync::Arc;

use gpui::{AppContext, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use tokio::runtime::Runtime;
use tracing_subscriber::EnvFilter;

use crate::assets::AscAssets;
use crate::workspace::AscWorkspace;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let runtime = Arc::new(
        Runtime::new().expect("failed to initialize Tokio runtime"),
    );

    Application::new().with_assets(AscAssets).run(move |cx| {
        let bounds = Bounds::centered(None, size(px(740.0), px(600.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("ASC".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            ..Default::default()
        };

        let rt = Arc::clone(&runtime);
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| AscWorkspace::new(rt, window, cx))
        })
        .expect("failed to open ASC GPUI window");
    });
}
