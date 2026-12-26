#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod app;
mod audio;
mod camera;
mod canvas;
mod colors;
mod commands;
mod dialogs;
mod drawings;
mod files;
mod film;
mod flip;
mod gpu;
mod graph;
mod groups;
mod keyrows;
mod keys;
mod layers;
mod library;
mod light_table;
mod memory;
mod motion_tool;
mod nodes;
mod panels;
mod pegs;
mod player;
mod prefs;
mod presets;
mod preview;
mod repeat;
mod rough;
mod shortcuts;
mod sounds;
mod spaces;
mod swap;
mod tablet;
mod theme;
mod thumbs;
mod timeline;
mod timing;
mod transform_tool;

use std::path::PathBuf;

fn main() -> eframe::Result {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let mut args = std::env::args_os().skip(1).peekable();
    if args.next_if(|a| a == "mcp").is_some() {
        // Settings that are not in the usual place.
        if let Some(home) = args.next() {
            std::env::set_var("ANIMA_HOME", home);
        }
        ai::server::run();
        return Ok(());
    }
    let mut open: Vec<PathBuf> = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some("--version" | "-V") => {
                println!("Anima {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "Usage: anima [FILE ...]\nOpens .anima, .tvpp, .psd, .abr, picture and sound files.\n\n\
                     anima mcp\nWhat AI apps start to work with the window that is open. See View, Connect AI apps."
                );
                return Ok(());
            }
            _ => open.push(std::path::absolute(&arg).unwrap_or(arg.into())),
        }
    }

    let viewport = egui::ViewportBuilder::default()
        .with_title("Anima")
        .with_app_id("anima")
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([900.0, 560.0])
        .with_drag_and_drop(true);
    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        // One frame of latency at most: the line should stick to the pen.
        wgpu_options: egui_wgpu::WgpuConfiguration {
            surface: egui_wgpu::SurfaceConfig::LOW_LATENCY,
            ..Default::default()
        },
        event_loop_builder: Some(Box::new(|_builder| {
            // Pen pressure on Linux comes from the X server, so prefer X11
            // (XWayland on Wayland desktops). ANIMA_WAYLAND=1 opts out.
            #[cfg(all(unix, not(target_os = "macos")))]
            if std::env::var_os("DISPLAY").is_some() && std::env::var_os("ANIMA_WAYLAND").is_none() {
                use winit::platform::x11::EventLoopBuilderExtX11;
                _builder.with_x11();
            }
        })),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Anima",
        options,
        Box::new(move |cc| {
            let render = cc.wgpu_render_state.as_ref().ok_or("no graphics device")?;
            let budget = memory::Budget::of(&render.adapter.get_info());
            anima_core::image::set_raw_limit(budget.pixels);
            let gpu = gpu::CanvasGpu::new(&render.device, render.target_format, budget.tiles, budget.frames);
            let kept = gpu.frames();
            render.renderer.write().callback_resources.insert(gpu);
            tablet::init(cc);
            let mut app = app::App::new(cc, open);
            app.reel.kept = kept;
            Ok(Box::new(app))
        }),
    )
}
