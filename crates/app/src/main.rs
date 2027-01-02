//! Keymaster: cut 3D models into parts that fit together.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod apart;
mod app;
mod camera;
mod edge;
mod flatten;
mod folds;
mod ink;
mod joint;
mod meet;
mod model;
mod natural;
mod own;
mod panels;
mod render;
mod resize;
mod review;
mod script;
mod shape;
mod several;
mod theme;
mod thinview;
mod trial;
mod tug;
mod update;
mod viewport;
mod way;

use eframe::egui;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--review") {
        return review::run(&args[i + 1..]);
    }
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default();
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("Keymaster")
            .with_title("Keymaster")
            .with_icon(icon)
            .with_inner_size([1360.0, 900.0])
            .with_min_inner_size([980.0, 620.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        persist_window: !std::env::args().any(|a| a == "--script"),
        ..Default::default()
    };
    // Direct3D 12 first on Windows, with whatever else the machine has behind it.
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(s) = &mut options.wgpu_options.wgpu_setup {
        s.power_preference = eframe::egui_wgpu::wgpu::PowerPreference::HighPerformance;
        if cfg!(windows) && std::env::var_os("WGPU_BACKEND").is_none() {
            s.instance_descriptor.backends = eframe::egui_wgpu::wgpu::Backends::DX12 | eframe::egui_wgpu::wgpu::Backends::GL;
        }
    }
    let run = eframe::run_native("Keymaster", options, Box::new(|cc| Ok(Box::new(app::App::new(cc)?))));
    if let Err(e) = run {
        // Without a window there is nothing of our own to show this in.
        rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("Keymaster could not start")
            .set_description(format!("Keymaster needs a graphics driver with Direct3D 12. Updating the graphics driver usually fixes this.\n\n{e}"))
            .show();
        std::process::exit(1);
    }
}
