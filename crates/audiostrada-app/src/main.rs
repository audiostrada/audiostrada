mod audio;
mod cli;
mod dynamics;
mod instrument;
mod license;
mod logging;
mod measure;
mod plugins;
mod prefs;
mod preset_report;

use std::cell::RefCell;
use std::process::ExitCode;
use std::rc::Rc;

use audiostrada_ui::document::{AppDirs, Document};
use cli::Command;

audiostrada_rt::install_alloc_checker!();

fn main() -> ExitCode {
    let command = match cli::parse(std::env::args().skip(1)) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("error: {e}\n\n{}", cli::USAGE);
            return ExitCode::FAILURE;
        }
    };
    if let Command::Run(run) = &command {
        use_profile(run);
    }
    logging::init(matches!(command, Command::Run(_)));
    let result = match command {
        Command::Run(run) => run_ui(&run),
        Command::Help => {
            println!("{}", cli::USAGE);
            Ok(())
        }
        Command::Diagnose => {
            audio::diagnose();
            Ok(())
        }
        Command::Devices(args) => audio::devices(&args),
        Command::Tone(args) => audio::tone(&args),
        Command::Monitor(args) => audio::monitor(&args),
        Command::Play(args) => audio::play(&args),
        Command::Render(args) => audio::render(&args),
        Command::Latency(args) => audio::latency(&args),
        Command::Compare(args) => audio::compare(&args),
        Command::Plugins { rescan } => plugins::list(rescan),
        Command::PluginScan(format, path) => {
            audiostrada_plugins::quiet_failures();
            plugins::scan_one(&format, &path)
        }
        Command::PluginHost => {
            audiostrada_plugins::quiet_failures();
            audiostrada_plugins::sandbox::run_host();
            Ok(())
        }
        Command::Mcp { connect: None } => {
            // The plugins installed, as in the window and `render`.
            let mut backend = audiostrada_ui::control::Headless::with_plugins(
                audio::plugin_database(&prefs::Prefs::load().ui, false),
            );
            let stdin = std::io::stdin();
            audiostrada_ui::control::serve(&mut backend, stdin.lock(), std::io::stdout())
                .map_err(Into::into)
        }
        Command::Mcp {
            connect: Some(port),
        } => audiostrada_ui::control::serve_remote(port).map_err(anyhow::Error::msg),
        Command::Measure(args) => measure_command(args),
        Command::MeasureReport { files, output } => measure::report(&files, &output),
        Command::MeasureDynamics { references, out } => dynamics::references(&references, &out),
        Command::PluginParams(query) => measure::plugin_params(&query),
        Command::MeasurePresets(args) => preset_report::run(&args),
        Command::MeasureInstrument(args) => instrument::run(&args),
        Command::MeasureInstrumentReport { files, output } => instrument::report(&files, &output),
        Command::License(cli::LicenseCommand::Keygen) => license::keygen(),
        Command::License(cli::LicenseCommand::Check { file, key }) => license::check(&file, &key),
        Command::License(cli::LicenseCommand::Issue {
            secret_file,
            name,
            email,
            until,
            commercial,
        }) => license::issue(&secret_file, &name, &email, &until, commercial),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn measure_command(args: cli::MeasureArgs) -> anyhow::Result<()> {
    if let Some(file) = &args.references {
        let out = args.out.unwrap_or_else(|| "fingerprints".into());
        return measure::references(file, &out);
    }
    let name = args.console.unwrap_or_default();
    let amount = args.amount.unwrap_or(50.0);
    let reference = measure::Reference {
        name: format!("{name} {amount:.0}%{}", if args.bus { " bus" } else { "" }),
        console: Some(name),
        amount,
        bus: args.bus,
        noise: args.noise,
        ..Default::default()
    };
    let print = measure::one(&reference)?;
    let out = args.out.unwrap_or_else(|| "fingerprint.json".into());
    measure::save(&print, &out)?;
    println!("{} → {}", print.name, out.display());
    Ok(())
}

/// A profile in place of the user's folders, set before anything reads them (the log first).
fn use_profile(run: &cli::RunArgs) {
    let root = if run.fresh {
        audiostrada_core::scratch::dir("fresh")
    } else if let Some(dir) = &run.profile {
        dir.clone()
    } else {
        return;
    };
    audiostrada_core::profile::set(root.clone());
    if let Some(config) = audiostrada_core::profile::config_dir() {
        audiostrada_license::set_dir(config);
    }
    if run.fresh {
        eprintln!(
            "Fresh start: settings kept in {} and thrown away at the next start",
            root.display()
        );
    }
}

fn app_dirs() -> AppDirs {
    // A capture of an effect's window (a development aid) neither offers a recovery nor
    // leaves one.
    let capture = std::env::var_os("AUDIOSTRADA_SCREENSHOT_EFFECT").is_some();
    AppDirs {
        recovery: audiostrada_core::profile::data_dir()
            .filter(|_| !capture)
            .map(|d| d.join("audiostrada").join("recovery")),
        peaks: audiostrada_core::profile::cache_dir().map(|d| d.join("audiostrada").join("peaks")),
        recordings: audiostrada_core::profile::data_dir()
            .map(|d| d.join("audiostrada").join("recordings")),
    }
}

/// Closes the console Windows opens for a console program started from the Start menu or
/// Explorer; a console shared with a shell (command line use) stays.
#[cfg(windows)]
fn detach_own_console() {
    let mut processes = [0u32; 2];
    // SAFETY: plain calls with a valid buffer.
    unsafe {
        if windows::Win32::System::Console::GetConsoleProcessList(&mut processes) == 1 {
            let _ = windows::Win32::System::Console::FreeConsole();
        }
    }
}

fn run_ui(run: &cli::RunArgs) -> anyhow::Result<()> {
    let files = &run.files;
    #[cfg(windows)]
    detach_own_console();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "AudioStrada starting");
    audiostrada_ui::install_crash_reports(logging::path());
    let first_start = prefs::Prefs::first_start();
    let prefs = Rc::new(RefCell::new(prefs::Prefs::load()));
    let dirs = app_dirs();
    let project_file = files.iter().find(|f| audio::is_project(f));
    let recovery = audiostrada_ui::RecoveryOffer::find(project_file.map(|p| p.as_path()), &dirs);
    // Before the project, so that its plugins load with it.
    let database = audio::plugin_database(&prefs.borrow().ui, run.disable_plugins);
    let doc = if recovery.is_some() {
        let mut doc = Document::new(dirs.clone());
        doc.set_plugins(database);
        doc
    } else {
        audio::load_document(files, dirs.clone(), database)?
    };
    let doc = Rc::new(RefCell::new(doc));
    let mut host = audiostrada_ui::AudioHost::new({
        let doc = Rc::clone(&doc);
        Box::new(move |info| {
            Box::new(
                doc.borrow_mut()
                    .processor(info.sample_rate, info.buffer_size as usize),
            )
        })
    });
    host.set_jack_command(
        prefs
            .borrow()
            .audio
            .jack_command
            .as_deref()
            .unwrap_or_default(),
    );
    let (backend, config, mut recent, ui_prefs) = {
        let prefs = prefs.borrow();
        (
            prefs.audio.backend(),
            prefs.audio.config(),
            prefs.recent.clone(),
            prefs.ui.clone(),
        )
    };
    // A sleeping output (a screen's, over DisplayPort) takes seconds to start on macOS: the
    // window opens meanwhile. Elsewhere some drivers (ASIO) belong to the thread opening them.
    if cfg!(target_os = "macos") {
        if let Some(rate) = config.sample_rate {
            doc.borrow_mut().expect_rate(rate);
        }
        host.start_in_background(backend, config);
    } else {
        host.start(backend, config);
    }
    if let Some(paths) = doc.borrow().paths() {
        recent.retain(|p| *p != paths.file);
        recent.insert(0, paths.file.clone());
    }
    let hooks = audiostrada_ui::Hooks {
        audio_changed: {
            let prefs = Rc::clone(&prefs);
            Box::new(move |host| {
                let mut prefs = prefs.borrow_mut();
                prefs.audio = prefs::AudioPrefs::from_config(host.kind(), host.config());
                let command = host.jack_command();
                prefs.audio.jack_command = (!command.is_empty()).then(|| command.to_owned());
                prefs.save();
            })
        },
        recent_changed: {
            let prefs = Rc::clone(&prefs);
            Box::new(move |recent| {
                let mut prefs = prefs.borrow_mut();
                prefs.recent = recent.to_vec();
                prefs.save();
            })
        },
        ui_changed: {
            let prefs = Rc::clone(&prefs);
            Box::new(move |ui| {
                let mut prefs = prefs.borrow_mut();
                prefs.ui = ui.clone();
                prefs.save();
            })
        },
        plugin_scan: Box::new(|extra, full, progress| {
            let cache = plugins::database_path()
                .unwrap_or_else(|| std::env::temp_dir().join("audiostrada-plugins.json"));
            let exe = audiostrada_plugins::own_executable().unwrap_or_else(|| "audiostrada".into());
            if full {
                audiostrada_plugins::scan::scan_in_background(cache, extra, exe, true, progress)
            } else {
                audiostrada_plugins::scan::scan_new_in_background(cache, extra, exe, progress)
            }
        }),
    };

    let mut app =
        audiostrada_ui::AudioStradaApp::new(host, doc, dirs, ui_prefs, recent, recovery, hooks);
    if let Some(port) = run.control {
        app.listen(port).map_err(anyhow::Error::msg)?;
    }
    if first_start {
        app.open_setup();
    }
    audiostrada_ui::run(app).map_err(|e| anyhow::anyhow!("{e}"))?;
    // Updated AppImage: the new version starts once this one has let the sound card go.
    if let Some(program) = audiostrada_ui::appimage::take_restart() {
        std::process::Command::new(program).spawn()?;
    }
    Ok(())
}
