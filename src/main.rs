#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use ternarycode::instance::Instance;

/// Metal (through wgpu) on macOS; OpenGL elsewhere, which opens a window faster.
#[cfg(target_os = "macos")]
const RENDERER: eframe::Renderer = eframe::Renderer::Wgpu;
#[cfg(not(target_os = "macos"))]
const RENDERER: eframe::Renderer = eframe::Renderer::Glow;

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version" | "-V") => {
            println!("TernaryCode {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        // The same as the separate `ternarycode-hook` program (which is what hooks run, since
        // it starts much faster than this one).
        Some("hook") => std::process::exit(tc_agent::client::run(&args[1..])),
        Some("call" | "tools") => std::process::exit(tc_agent::mcp::cli(&args)),
        // `ternarycode browse <address>` in a pane: the page opens in the project's browser.
        Some("browse") => std::process::exit(tc_agent::client::browse(&args[1..])),
        _ => {}
    }
    ternarycode::app::mark_process_start();
    // A restart in place (an update): the terminals the previous run handed over are taken over
    // below, by this process, which must stay the one their programs belong to.
    #[cfg(unix)]
    let restarted = ternarycode::handoff::read_at_launch();
    #[cfg(not(unix))]
    let restarted = false;
    // Read before the cleanup takes it out (panes must not inherit it).
    let detached = std::env::var_os("TERNARYCODE_DETACHED").is_some();
    ternarycode::platform::clean_inherited_env();
    install_crash_log();
    ternarycode::platform::raise_open_files_limit();
    let targets = ternarycode::instance::targets(args);
    // From a terminal, with no TernaryCode running: start it apart from the terminal.
    if !restarted && !ternarycode::instance::is_running() && ternarycode::cli::launch_detached(&targets, detached) {
        return Ok(());
    }
    let (lock, inbox) = match ternarycode::instance::acquire(&targets) {
        Instance::Unavailable if !restarted => {
            report_start_failure(ternarycode::i18n::t("Could not open the workspace. Check whether another TernaryCode window is still starting or the data folder is unavailable."));
            return Ok(());
        }
        Instance::Forwarded if !restarted => return Ok(()),
        // After an in-place restart (`exec`), this process owns the handed-over live child PTYs
        // and open master fds: never abandon them if another launch raced the lock during `exec`.
        Instance::Forwarded | Instance::Unavailable => {
            use ternarycode::paths;
            for path in [paths::settings_file(), paths::workspace_file(), paths::automations_file()] {
                tc_core::persist::protect(&path);
            }
            (None, None)
        }
        Instance::Primary { lock, inbox } => (lock, inbox),
    };
    // Reading damaged settings may repair them. Only do this in the owning process.
    let mut settings: tc_core::model::Settings =
        tc_core::persist::load_json(&ternarycode::paths::settings_file());
    settings.sanitize();
    let open: Vec<std::path::PathBuf> = targets.into_iter().map(Into::into).collect();
    ternarycode::platform::disable_window_tabbing();
    let start = std::rc::Rc::new(std::cell::RefCell::new(Some((open, inbox))));
    // The app is created by whichever attempt opens a window.
    let attempt = |renderer: eframe::Renderer| {
        let start = start.clone();
        eframe::run_native(
            "TernaryCode",
            native_options(settings.window, renderer),
            Box::new(move |cc| {
                let (open, inbox) = start.borrow_mut().take().expect("the app starts once");
                Ok(Box::new(ternarycode::app::App::new(cc, open, inbox)))
            }),
        )
    };
    let result = attempt(RENDERER);
    // Windows without OpenGL 2 (a virtual machine, Remote Desktop, no graphics driver): Direct3D
    // 12, in software when there is no graphics card.
    #[cfg(windows)]
    let result = match result {
        Err(_) if start.borrow().is_some() => attempt(eframe::Renderer::Wgpu),
        other => other,
    };
    drop(lock);
    if let Err(e) = &result {
        report_start_failure(e);
    }
    result
}

/// A window that can't open is said in a dialog: on Windows and Linux nobody sees the console.
fn report_start_failure(error: impl std::fmt::Display) {
    eprintln!("TernaryCode could not open its window: {error}");
    #[cfg(not(target_os = "macos"))]
    {
        let _ = rfd::MessageDialog::new()
            .set_level(rfd::MessageLevel::Error)
            .set_title("TernaryCode")
            .set_description(format!("TernaryCode could not open its window:\n\n{error}"))
            .show();
    }
}

fn native_options(saved: Option<[f32; 4]>, renderer: eframe::Renderer) -> eframe::NativeOptions {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("TernaryCode")
        .with_app_id(if cfg!(target_os = "linux") {
            "ternarycode"
        } else {
            "dev.ternarycode.app"
        })
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([720.0, 440.0])
        .with_transparent(true)
        .with_icon(window_icon());
    // macOS: the sidebar and header run under a transparent title bar (the window buttons sit
    // in the sidebar's top row; the header drags the window).
    #[cfg(target_os = "macos")]
    {
        // eframe skips drawing fully occluded windows. Let native UI tests
        // opt in to keeping the disposable window visible while capturing it.
        #[cfg(debug_assertions)]
        if std::env::var_os("TERNARYCODE_DEV_SCRIPT").is_some()
            && std::env::var_os("TERNARYCODE_DEV_KEEP_VISIBLE").is_some()
        {
            viewport = viewport.with_always_on_top();
        }
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    // Windows: no system caption; the top bar is the title bar (window buttons at its right,
    // drag to move, double-click to maximise) and the app draws its own resize edges.
    #[cfg(windows)]
    {
        viewport = viewport.with_decorations(false);
    }
    if let Some([x, y, w, h]) = saved {
        // A place far off the screens (a display unplugged since) or corrupt non-finite values
        // are left to the system so swapchain creation can never fail.
        if x.is_finite() && y.is_finite() && (-200.0..8000.0).contains(&x) && (0.0..8000.0).contains(&y) {
            viewport = viewport.with_position([x, y]);
        }
        if w.is_finite() && h.is_finite() && (400.0..=4096.0).contains(&w) && (300.0..=4096.0).contains(&h) {
            viewport = viewport.with_inner_size([w, h]);
        }
    }
    eframe::NativeOptions {
        viewport,
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS as _;
            builder.with_default_menu(false);
        })),
        // Linux: an X11 window where the desktop has one (XWayland under Wayland), so that pages
        // show in it (the page helper lays them in the window; Wayland has no such windows).
        // `TERNARYCODE_WAYLAND=1`, or no page helper: the desktop's own kind of window.
        #[cfg(target_os = "linux")]
        event_loop_builder: x11_window().then(|| -> eframe::EventLoopBuilderHook {
            Box::new(|builder| {
                use winit::platform::x11::EventLoopBuilderExtX11 as _;
                builder.with_x11();
            })
        }),
        renderer,
        // Two drawables instead of three: a window-sized buffer less (tens of MB on a Retina
        // display) and input shown a frame sooner. Frames here take about a millisecond, so
        // the extra queued frame bought no smoothness.
        #[cfg(target_os = "macos")]
        wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
            surface: eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Whether the window is an X11 one under Wayland (see `native_options`).
#[cfg(target_os = "linux")]
fn x11_window() -> bool {
    let var = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    var("WAYLAND_DISPLAY") && var("DISPLAY") && !var("TERNARYCODE_WAYLAND") && ternarycode::browser_linux::available()
}

/// The window and taskbar icon. On macOS the .app bundle's icon is the Dock's: an empty icon
/// keeps it (without one, eframe would put its own logo in the Dock while the app runs).
fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        return egui::IconData::default();
    }
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon_256.png")).unwrap_or_default()
}

/// Writes a report to the logs folder when something panics, then runs the default hook. One
/// report per place in the code and a few per run: a bug hit on every frame (the app recovers
/// from it) would otherwise write one a second.
fn install_crash_log() {
    const MAX_REPORTS: usize = 10;
    let default = std::panic::take_hook();
    let reported = std::sync::Mutex::new(std::collections::HashSet::new());
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()));
        let first = reported
            .lock()
            .is_ok_and(|mut seen| seen.len() < MAX_REPORTS && seen.insert(place));
        let dir = ternarycode::paths::logs_dir();
        if first && std::fs::create_dir_all(&dir).is_ok() {
            let thread = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .to_string();
            let report = format!(
                "TernaryCode {} panicked on thread '{thread}' at {}\n{info}\n\n{}\n",
                env!("CARGO_PKG_VERSION"),
                chrono::Local::now().to_rfc3339(),
                std::backtrace::Backtrace::force_capture(),
            );
            static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let name = format!(
                "panic-{}-{}-{seq}.log",
                chrono::Local::now().format("%Y%m%d-%H%M%S"),
                std::process::id(),
            );
            let _ = std::fs::write(dir.join(name), report);
        }
        default(info);
    }));
}
