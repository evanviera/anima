#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adjust;
mod ai;
mod app;
#[cfg(target_os = "macos")]
mod appmenu;
mod around;
mod audio;
mod brush_panel;
mod camera;
mod canvas;
mod colors;
mod commands;
mod dialogs;
mod dock;
mod drawings;
mod files;
mod film;
mod flip;
mod frame;
mod glide;
mod gpu;
mod gradients;
mod graph;
mod groups;
mod guides;
mod held;
mod keyrows;
mod keys;
mod lasso_fill;
mod layers;
mod library;
mod light_table;
mod memory;
mod menus;
mod motion_tool;
mod nodes;
mod outline;
mod palettes;
mod panels;
mod paper;
mod pegs;
mod picker;
mod player;
mod prefs;
mod presets;
mod preview;
mod push_tool;
#[cfg(target_os = "macos")]
mod quit;
mod record;
mod reference;
mod repeat;
mod resizing;
mod rough;
mod select;
mod shortcuts;
mod shots;
mod sounds;
mod spaces;
mod swap;
mod tablet;
mod theme;
mod thumbs;
mod timeline;
mod timing;
mod transform_tool;
mod update;

use std::path::PathBuf;

/// Asks for textures as large as are useful, so that there is room around the
/// frame of large projects.
fn large_textures() -> egui_wgpu::WgpuSetup {
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    let usual = setup.device_descriptor.clone();
    setup.device_descriptor = std::sync::Arc::new(move |adapter| {
        let mut d = usual(adapter);
        let side = &mut d.required_limits.max_texture_dimension_2d;
        *side = adapter.limits().max_texture_dimension_2d.clamp(*side, 16384);
        d
    });
    setup.into()
}

/// Every scene that the film is linked to is a file that stays open. macOS
/// allows only 256 of them if nobody asks for more.
#[cfg(unix)]
fn allow_many_files() {
    use rustix::process::{getrlimit, setrlimit, Resource::Nofile};
    let mut limit = getrlimit(Nofile);
    let most = limit.maximum.unwrap_or(u64::MAX).min(8192);
    if limit.current.is_some_and(|n| n < most) {
        limit.current = Some(most);
        if let Err(e) = setrlimit(Nofile, limit) {
            log::warn!("no more than the usual number of files: {e}");
        }
    }
}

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
    if args.next_if(|a| a == "update").is_some() {
        if let Err(e) = update::from_command_line(args.next().is_some_and(|a| a == "--again")) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let mut open: Vec<PathBuf> = Vec::new();
    for arg in args {
        match arg.to_str() {
            Some("--version" | "-V") => {
                println!("Anima {}", update::VERSION);
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!(
                    "Usage: anima [FILE ...]\nOpens .anima, .tvpp, .sbpz, .psd, .abr, picture and sound files.\n\n\
                     anima mcp\nWhat AI apps start to work with the window that is open. See Help, Connect AI apps.\n\n\
                     anima update [--again]\nInstalls the newest version, with --again even if it is there already."
                );
                return Ok(());
            }
            _ => open.push(std::path::absolute(&arg).unwrap_or(arg.into())),
        }
    }

    #[cfg(unix)]
    allow_many_files();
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
            wgpu_setup: large_textures(),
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
            anima_core::doc::set_largest_sheet(render.device.limits().max_texture_dimension_2d);
            let gpu = gpu::CanvasGpu::new(&render.device, render.target_format, budget.tiles, budget.frames);
            let kept = gpu.frames();
            render.renderer.write().callback_resources.insert(gpu);
            tablet::init(cc);
            #[cfg(target_os = "macos")]
            quit::init(&cc.egui_ctx);
            #[cfg(target_os = "macos")]
            appmenu::init(&cc.egui_ctx);
            let mut app = app::App::new(cc, open);
            app.reel.kept = kept;
            Ok(Box::new(app))
        }),
    )
}
