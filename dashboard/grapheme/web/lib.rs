use grapheme_ui::{GraphemeSurface, install};
use rndr_core::{App, Layout, LogicalSize, Size, WindowConfig};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
pub fn start(model: &str, width: u32, height: u32) {
    console_error_panic_hook::set_once();
    let mut app = App::new();
    install(&mut app);
    app.world_mut().insert_resource(WindowConfig {
        title: "Samsara · Run history".into(),
        size: LogicalSize::new(width as f32, height as f32),
        ..WindowConfig::default()
    });
    let parent = app.world_mut().spawn((Layout {
        width: Size::Fill,
        height: Size::Fill,
        ..Layout::column()
    },));
    let mut surface = GraphemeSurface::mount(
        app.world_mut(),
        parent,
        include_str!("../history.gr"),
        Some("Dashboard"),
    )
    .expect("mount Dashboard");
    surface
        .session()
        .invoke(
            "Refresh",
            Some(serde_json::from_str(model).expect("view model")),
        )
        .expect("load history");
    surface.sync(app.world_mut()).expect("sync Dashboard");
    surface.drive(&mut app).expect("drive Dashboard");
    rndr_render::run(app);
}
