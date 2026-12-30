#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! `frame-ui` desktop manager entry point.
//!
//! Launches the Wallpaper Engine–inspired library browser, property inspector, display map,
//! settings panel, and persistent Windows system tray supervisor.

use std::path::PathBuf;

use frame_ui::{UiApp, UiAppConfig};

fn init_logging() {
    let dir = frame_ui::logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    let log_path = dir.join("frame-rust.log");
    // Cap log file growth on startup so disk usage never exceeds ~2 MiB.
    if let Ok(meta) = std::fs::metadata(&log_path)
        && meta.len() > 2 * 1024 * 1024
    {
        let backup = dir.join("frame-rust.prev.log");
        let _ = std::fs::rename(&log_path, &backup);
    }

    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let writer = std::sync::Mutex::new(file);
        tracing_subscriber::fmt()
            .with_target(false)
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .with_writer(writer)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_target(false)
            .with_max_level(tracing::Level::INFO)
            .init();
    }
}

fn install_panic_logging() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("unhandled panic: {info}");
        default_hook(info);
    }));
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    init_logging();
    install_panic_logging();
    if args.iter().any(|a| a == "--probe-workshop") {
        let q = frame_ui::workshop::WorkshopQuery {
            request: 0,
            sort: args
                .iter()
                .position(|a| a == "--sort")
                .and_then(|i| args.get(i + 1))
                .map_or_else(|| "trend".to_string(), Clone::clone),
            search: String::new(),
            wallpaper_type: String::new(),
            age_rating: "Everyone".to_string(),
            required_tags: Vec::new(),
            hide_anime: false,
            page: 1,
        };
        let res = frame_ui::workshop::fetch_workshop_page(&q, &std::collections::BTreeSet::new());
        if let Some(err) = res.error {
            eprintln!("Workshop probe error: {err}");
            std::process::exit(1);
        }
        println!(
            "Steam Workshop live OK: page={}/{} total={} fetched={}",
            res.page,
            res.total_pages,
            res.total_count,
            res.items.len()
        );
        for item in res.items.iter().take(5) {
            println!(
                "  [{}] {} ({}, subs={})",
                item.id, item.title, item.wallpaper_type, item.subscriptions
            );
        }
        return;
    }
    if args.iter().any(|a| a == "--probe-sources") {
        let mut failed = false;
        for src in ["wallhaven", "nasa", "wikimedia", "motionbgs", "wallsflow"] {
            let q = frame_ui::sources::ExternalSourceQuery {
                request: 0,
                source: src.to_string(),
                search: String::new(),
                sort: if src == "wallhaven" {
                    "toplist".to_string()
                } else {
                    String::new()
                },
                resolution: String::new(),
                hide_anime: false,
                page: 1,
            };
            let res = frame_ui::sources::fetch_external_source_page(
                &q,
                &std::collections::BTreeSet::new(),
            );
            if let Some(err) = res.error {
                eprintln!("[FAIL] {src}: {err}");
                failed = true;
            } else {
                println!(
                    "[OK]   {src}: page={}/{} total={} fetched={}",
                    res.page,
                    res.total_pages,
                    res.total_count,
                    res.items.len()
                );
                for it in res.items.iter().take(2) {
                    println!(
                        "       - [{}] {} ({}, {}, {})",
                        it.id,
                        it.title,
                        it.wallpaper_type,
                        it.resolution.as_deref().unwrap_or("-"),
                        it.license
                    );
                }
            }
        }
        if failed {
            std::process::exit(1);
        }
        return;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let devtools = if false {
            "Enable WebView2 DevTools (F12)"
        } else {
            "Enable web developer tools"
        };
        println!(
            "frame-ui — Live Wallpaper Engine Desktop Manager\n\
             Usage: frame-ui [--minimized] [--devtools] [--no-resume] [--seconds N] [--config <path>]\n\n\
             Flags:\n\
               --minimized      Start directly in the system tray (0 MB UI RAM)\n\
               --devtools       {devtools}\n\
               --no-resume      Do not auto-launch the saved default wallpaper on startup\n\
               --seconds N      Auto-exit after N seconds (for smoke testing)\n\
               --config <path>  Override settings.json path"
        );
        return;
    }

    let config = UiAppConfig {
        start_minimized: args.iter().any(|a| a == "--minimized"),
        devtools: args.iter().any(|a| a == "--devtools"),
        auto_resume: !args.iter().any(|a| a == "--no-resume"),
        max_seconds: parse_u64_flag(&args, "--seconds"),
        config_path: parse_str_flag(&args, "--config").map(PathBuf::from),
    };

    // Enforce single-instance for normal desktop launches: if another frame-rust is already
    // running (even minimized to tray), wake & focus it and exit this duplicate process cleanly.
    let instance_guard = if config.max_seconds.is_none() {
        match frame_ui::instance::SingleInstanceGuard::acquire() {
            Ok(Some(guard)) => Some(guard),
            Ok(None) => {
                tracing::info!(
                    "frame-rust is already running; signaled existing instance to focus"
                );
                return;
            }
            Err(err) => {
                tracing::warn!("single-instance check failed ({err}); continuing launch");
                None
            }
        }
    } else {
        None
    };

    let start_res = UiApp::start(config).map(|app| match instance_guard {
        Some(g) => app.with_single_instance(g),
        None => app,
    });
    match start_res.and_then(UiApp::run) {
        Ok(()) => {}
        Err(err) => {
            tracing::error!("fatal frame-ui error: {err}");
            eprintln!("frame-ui error: {err}");
            std::process::exit(1);
        }
    }
}

fn parse_str_flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].as_str())
}

fn parse_u64_flag(args: &[String], name: &str) -> Option<u64> {
    parse_str_flag(args, name).and_then(|v| v.parse::<u64>().ok())
}
