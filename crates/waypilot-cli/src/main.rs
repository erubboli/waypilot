use std::process::ExitCode;

use clap::{Parser, Subcommand};
use waypilot_core::demo::synthetic_desktop_context;
use waypilot_core::policy::SensitiveShield;
use waypilot_grounding::{
    build_grounded_guidance, inspect_accessible_window, inspect_live_window, inspect_region_ocr,
};
use waypilot_hyprland::doctor::run_doctor;
use waypilot_hyprland::ipc::query_live_desktop_context;
use waypilot_ui::app::{GuiLaunchOptions, run_gui};
use waypilot_ui::control::{ControlCommand, send_control_command};

#[derive(Debug, Parser)]
#[command(
    name = "waypilot",
    version,
    about = "Open-source, Wayland-native, model-independent desktop copilot for Omarchy & Hyprland"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Launch directly in offline synthetic Demo Mode when no subcommand is given.
    #[arg(long)]
    demo: bool,
}

#[derive(Debug, Subcommand)]
enum ProviderCommand {
    /// List Codex availability and installed local Ollama model names.
    List,
    /// Check Codex ChatGPT login or an Ollama model's vision support. No image is sent.
    Test { model: String },
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Inspect Codex and local Ollama availability.
    Providers {
        #[command(subcommand)]
        command: ProviderCommand,
        #[arg(long, global = true)]
        json: bool,
    },
    /// Launch the floating GTK4 layer-shell command HUD and click-through reticle overlay.
    Gui {
        /// Log HUD actions and submitted questions locally. Avoid secrets. Replaces the previous debug session.
        #[arg(long)]
        debug: bool,
        /// Use synthetic offline desktop fixture instead of live Hyprland window capture.
        #[arg(long)]
        demo: bool,
        /// Enable ChatGPT via Codex. Per-frame confirmation unless you opt into bounded Continuous mode.
        #[arg(long, value_parser=["codex"], conflicts_with_all=["demo","show_demo_overlay","ollama"])]
        provider: Option<String>,
        /// Enable Ask Ollama with a local vision model during explicit window sharing.
        #[arg(long, value_name = "MODEL", conflicts_with_all = ["demo", "show_demo_overlay"])]
        ollama: Option<String>,
        /// Offer one approved pointer gesture at an exact local region label (Hyprland only).
        #[arg(long,conflicts_with_all=["demo","provider","ollama","show_demo_overlay"])]
        virtual_pointer: bool,
        /// Immediately scan the active window and display grounded reticles on startup.
        #[arg(long, alias = "scan")]
        show_demo_overlay: bool,
    },
    /// Show the private gui --debug trace, including submitted questions, as JSON lines.
    Logs {
        /// Keep following the current and subsequent debug sessions.
        #[arg(long, conflicts_with = "last_session")]
        follow: bool,
        /// Print the latest debug session and exit (default).
        #[arg(long)]
        last_session: bool,
    },
    /// Probe Wayland, Hyprland IPC, XDG portals, PipeWire, AT-SPI2, OCR, and Omarchy integration.
    Doctor {
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Read current focused window, workspace windows, monitor scale, and Sensitive-Shield status.
    Context {
        /// Return offline synthetic demo fixture instead of querying Hyprland.
        #[arg(long)]
        demo: bool,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Inspect the focused window locally with AT-SPI2 and region OCR by default.
    Inspect {
        /// Use only AT-SPI2 controls for the focused window, without capturing pixels.
        #[arg(long, conflicts_with = "ocr_only")]
        accessibility_only: bool,
        /// Inspect the screen region with OCR only, without querying AT-SPI2.
        #[arg(long)]
        ocr_only: bool,
        /// Optional UI label or control query to locate (e.g. "File", "Settings", "ROADMAP").
        #[arg(short, long, default_value = "")]
        query: String,
        /// Emit machine-readable JSON.
        #[arg(long)]
        json: bool,
    },
    /// Out-of-band Emergency Stop: immediately clear overlays and revoke active session tasks.
    Stop,
    /// Toggle live UI scan overlay on a running Waypilot GUI instance.
    ToggleDemo,
    /// Tuck or restore the running HUD without changing its task.
    ToggleHud,
    /// Request the next observation in an active walkthrough. Never approves a preview.
    Continue,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    match cli.command {
        None => {
            let code = run_gui(GuiLaunchOptions {
                force_demo: cli.demo,
                ..Default::default()
            });
            ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
        }
        Some(Commands::Providers { command, json }) => {
            let api = waypilot_providers::Ollama::default();
            let result = match command {
                ProviderCommand::List => {
                    let codex = waypilot_providers::check_codex().map_or_else(
                        |e| e.to_string(),
                        |_| "Signed in with ChatGPT".into(),
                    );
                    let (models, error) = match api.list() {
                        Ok(models) => (models, None),
                        Err(e) => (vec![], Some(e.to_string())),
                    };
                    Ok(if json {
                        serde_json::json!({"models":models,"ollama_error":error,"codex":codex}).to_string()
                    } else {
                        let ollama = error.unwrap_or_else(|| models.join(", "));
                        format!("Codex: {codex}\nOllama: {ollama}")
                    })
                },
                ProviderCommand::Test { model } if model == "codex" => {
                    waypilot_providers::check_codex().map(|()| {
                        if json {
                            serde_json::json!({"provider":"codex","auth":"chatgpt","locality":"cloud"}).to_string()
                        } else {
                            "Codex: signed in with ChatGPT (cloud)".into()
                        }
                    })
                }
                ProviderCommand::Test { model } => api.check(&model).map(|info| {
                    if json {
                        serde_json::json!(info).to_string()
                    } else {
                        format!("{}: local vision model", info.name)
                    }
                }),
            };
            match result {
                Ok(out) => {
                    println!("{out}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    if json {
                        println!("{}", serde_json::json!({"error":err.to_string()}));
                    } else {
                        eprintln!("{err}");
                    }
                    ExitCode::FAILURE
                }
            }
        }
        Some(Commands::Logs { follow, .. }) => match waypilot_core::diagnostics::show(follow) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) if err.kind() == std::io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!(
                    "Cannot read diagnostic session ({}). Start waypilot gui --debug first.",
                    err.kind()
                );
                ExitCode::FAILURE
            }
        },
        Some(Commands::Gui {
            debug,
            demo,
            provider,
            ollama,
            virtual_pointer,
            show_demo_overlay,
        }) => {
            if cli.demo && virtual_pointer {
                eprintln!("Virtual pointer is unavailable in demo mode.");
                return ExitCode::from(2);
            }
            let log = if debug {
                match waypilot_core::diagnostics::start() {
                    Ok(session) => {
                        eprintln!(
                            "Debug: HUD actions and submitted questions are logged locally. Do not enter secrets. Use waypilot logs --follow."
                        );
                        Some(session)
                    }
                    Err(err) => {
                        eprintln!(
                            "Cannot start private diagnostics ({}). Check permissions or close another debug instance.",
                            err.kind()
                        );
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                None
            };
            let code = run_gui(GuiLaunchOptions {
                force_demo: demo,
                ollama_model: ollama,
                codex: provider.is_some(),
                virtual_pointer,
                auto_start_demo_overlay: show_demo_overlay,
            });
            if let Some(log) = log
                && log.finish().is_err()
            {
                eprintln!("Diagnostic log incomplete.");
                return ExitCode::FAILURE;
            }
            ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1))
        }
        Some(Commands::Doctor { json }) => {
            let report = run_doctor();
            if json {
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(e) => {
                        eprintln!("Failed to serialize doctor report: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                print_human_doctor(&report);
            }
            ExitCode::SUCCESS
        }
        Some(Commands::Context { demo, json }) => {
            let ctx = if demo {
                synthetic_desktop_context()
            } else {
                match query_live_desktop_context() {
                    Ok(live) => live,
                    Err(err) => {
                        if !json {
                            eprintln!(
                                "Note: Live Hyprland IPC unavailable ({err}); falling back to synthetic demo context."
                            );
                        }
                        synthetic_desktop_context()
                    }
                }
            };

            let shield = SensitiveShield::default();
            let shield_verdict = ctx
                .active_window
                .as_ref()
                .map(|w| shield.evaluate_window(w));

            if json {
                let payload = serde_json::json!({
                    "context": ctx,
                    "sensitive_shield": shield_verdict,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_default()
                );
            } else {
                println!(
                    "Compositor: {} (corner rounding: {}px, demo: {})",
                    ctx.compositor, ctx.corner_rounding, ctx.demo_mode
                );
                if let Some(mon) = &ctx.focused_monitor {
                    let b = mon.logical_bounds();
                    println!(
                        "Focused Monitor: {} ({}x{} px @ {:.2}x -> {:.0}x{:.0} logical, WS {})",
                        mon.name,
                        mon.pixel_width,
                        mon.pixel_height,
                        mon.scale,
                        b.width,
                        b.height,
                        mon.active_workspace.name
                    );
                }
                if let Some(win) = &ctx.active_window {
                    println!(
                        "Active Window: {} · \"{}\" ({} @ {:.0},{:.0} {:.0}x{:.0})",
                        win.app_id,
                        win.title,
                        win.address,
                        win.bounds.x,
                        win.bounds.y,
                        win.bounds.width,
                        win.bounds.height
                    );
                } else {
                    println!("Active Window: <none>");
                }
                println!("Workspace Windows: {}", ctx.workspace_windows.len());
                if let Some(verdict) = shield_verdict {
                    println!("Sensitive Shield: {verdict:?}");
                }
            }
            ExitCode::SUCCESS
        }
        Some(Commands::Inspect {
            query,
            json,
            accessibility_only,
            ocr_only,
        }) => {
            let ctx = match query_live_desktop_context() {
                Ok(c) => c,
                Err(err) => {
                    eprintln!("Cannot inspect live window: {err}");
                    return ExitCode::FAILURE;
                }
            };
            let (Some(win), Some(mon)) = (&ctx.active_window, &ctx.focused_monitor) else {
                eprintln!("No active window or monitor found on current workspace.");
                return ExitCode::FAILURE;
            };
            let shield = SensitiveShield::default();
            let verdict = shield.evaluate_window(win);
            if !verdict.is_allowed() {
                eprintln!("Refusing to inspect protected window: {verdict:?}");
                return ExitCode::FAILURE;
            }
            let inspection = if accessibility_only {
                inspect_accessible_window(win, mon)
            } else if ocr_only {
                inspect_region_ocr(win, mon)
            } else {
                inspect_live_window(win, mon, None)
            };
            match inspection {
                Ok(snapshot) => {
                    let plan = build_grounded_guidance(&query, &snapshot);
                    if json {
                        let out = serde_json::json!({
                            "snapshot": snapshot,
                            "guidance_plan": plan,
                        });
                        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
                    } else {
                        if let Some(report) = &snapshot.accessibility {
                            println!(
                                "AT-SPI2: {:?} · {} controls · {} ms",
                                report.status, report.controls, report.elapsed_ms
                            );
                        }
                        println!("{}", plan.summary);
                        for step in &plan.steps {
                            println!(
                                "  [{}] {} ({})",
                                step.index, step.instruction, step.rationale
                            );
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("Grounding failed: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(command @ (Commands::ToggleHud | Commands::Continue)) => {
            let control = if matches!(command, Commands::ToggleHud) {
                ControlCommand::ToggleHud
            } else {
                ControlCommand::Continue
            };
            match send_control_command(&control) {
                Ok(ack) => {
                    println!("{ack}");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("{err}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(Commands::Stop) => match send_control_command(&ControlCommand::Stop) {
            Ok(ack) => {
                println!("Emergency Stop acknowledged: {ack}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
        Some(Commands::ToggleDemo) => match send_control_command(&ControlCommand::ToggleDemo) {
            Ok(ack) => {
                println!("Scan overlay toggled: {ack}");
                ExitCode::SUCCESS
            }
            Err(err) => {
                eprintln!("{err}");
                ExitCode::FAILURE
            }
        },
    }
}

fn print_human_doctor(r: &waypilot_hyprland::doctor::DoctorReport) {
    println!("=== Waypilot Environment Doctor ===");
    println!(
        "OS / Omarchy:     {} {}",
        if r.omarchy.is_omarchy {
            "Omarchy"
        } else {
            "Linux"
        },
        r.omarchy.omarchy_version.as_deref().unwrap_or("")
    );
    println!(
        "Wayland Display:  {}",
        r.wayland_display.as_deref().unwrap_or("<unset>")
    );
    println!(
        "Desktop Session:  {}",
        r.xdg_current_desktop.as_deref().unwrap_or("<unset>")
    );
    println!(
        "Hyprland Socket:  signature={} reachable={}",
        r.hyprland_signature_present, r.hyprland_socket_reachable
    );
    println!(
        "Layer-Shell GTK4: {}",
        if r.layer_shell_lib_present {
            "ready"
        } else {
            "missing"
        }
    );
    println!(
        "Portals:          ScreenCast={} Screenshot={} GlobalShortcuts={} FileChooser={} RemoteDesktop={}",
        r.portals.screencast,
        r.portals.screenshot,
        r.portals.global_shortcuts,
        r.portals.file_chooser,
        r.portals.remote_desktop
    );
    println!(
        "Perception/A11y:  PipeWire={} AT-SPI2={} TesseractOCR={}",
        r.pipewire_binary_present, r.atspi_bus_launcher_present, r.tesseract_ocr_present
    );
    println!("Interaction Plan: {}", r.recommended_interaction_tier);
    println!(
        "Omarchy Theme:    colors.toml={} accent={}",
        r.omarchy.theme_colors_found, r.omarchy.active_accent
    );
    println!(
        "Detected Agents:  {}",
        if r.omarchy.detected_provider_binaries.is_empty() {
            "<none in PATH>".to_string()
        } else {
            r.omarchy.detected_provider_binaries.join(", ")
        }
    );
    if !r.warnings.is_empty() {
        println!("\nNotes:");
        for w in &r.warnings {
            println!("  - {w}");
        }
    }
}
