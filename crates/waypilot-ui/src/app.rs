mod automation;
mod dock;
mod layout;
mod pointer;
mod share;
mod shortcuts;
mod targets;
mod walkthrough;
use share::Share;
use std::cell::RefCell;
use std::fs;
use std::rc::Rc;
use std::time::Duration;

use futures_util::StreamExt;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use waypilot_core::context::{DesktopContext, LogicalRect, MonitorInfo, WindowInfo};
use waypilot_core::demo::{synthetic_desktop_context, synthetic_guidance_plan};
use waypilot_core::diagnostics::{self, Hud, Route, hud};
use waypilot_core::policy::SensitiveShield;
use waypilot_core::session::SessionPhase;

fn trace_button(button: &impl IsA<gtk4::Button>, control: Hud) {
    button.connect_clicked(move |_| hud(control));
}
use waypilot_core::theme::OmarchyTheme;
use waypilot_hyprland::ipc::query_live_desktop_context;
use waypilot_runtime::{Resume, Runtime};

use crate::control::{ControlCommand, control_socket_path, spawn_control_listener};
use crate::layer_shell::{self, Edge, KeyboardMode, Layer};
use crate::overlay::AnnotationOverlay;

#[derive(Debug, Clone, Default)]
pub struct GuiLaunchOptions {
    pub force_demo: bool,
    pub virtual_pointer: bool,
    pub ollama_model: Option<String>,
    pub codex: bool,
    pub auto_start_demo_overlay: bool,
}

#[derive(Default, PartialEq, Eq)]
enum Refresh {
    #[default]
    Idle,
    Running,
    Superseded,
}

impl Refresh {
    fn request(&mut self, invalidate: bool) -> bool {
        if *self == Self::Idle {
            *self = Self::Running;
            return true;
        }
        if invalidate {
            *self = Self::Superseded;
        }
        false
    }

    fn accept_snapshot(&mut self) -> bool {
        if *self == Self::Superseded {
            *self = Self::Running;
            return false;
        }
        *self = Self::Idle;
        true
    }
}

const POINTER_INTERRUPTED: &str =
    "Pointer task interrupted by a desktop change. Check the window and locate again.";

struct UiState {
    session: Runtime,
    layout: layout::Layout,
    dock: dock::Controls,
    share: Share,
    share_btn: gtk4::Button,
    codex: bool,
    cloud_consent: gtk4::Button,
    retake: gtk4::Button,
    cloud_preview: gtk4::Picture,
    ollama_model: Option<String>,
    locate_btn: gtk4::Button,
    entry: gtk4::Entry,
    shield: SensitiveShield,
    context: DesktopContext,
    context_stale: bool,
    refresh: Refresh,
    pause_btn: gtk4::Button,
    /// Optional user-pinned target window address (cycles with Target button or `Ctrl+Tab`).
    pinned_window_address: Option<String>,
    force_demo: bool,
    status_notice: Option<String>,
    theme: OmarchyTheme,
    css_provider: gtk4::CssProvider,
    overlay: AnnotationOverlay,
    status_dot: gtk4::Label,
    phase_chip: gtk4::Label,
    target_btn: gtk4::Button,
    drawer_revealer_box: gtk4::Box,
    guidance_summary: gtk4::Label,
    step_detail_label: gtk4::Label,
    step_nav_box: gtk4::Box,
    prev_btn: gtk4::Button,
    next_btn: gtk4::Button,
    walkthrough: walkthrough::Panel,
    auto: automation::Controls,
    targets: targets::TargetPanel,
    pointer: Option<pointer::Panel>,
    step_counter_label: gtk4::Label,
    screenshot_box: gtk4::Box,
    screenshot_picture: gtk4::Picture,
    screenshot_name_label: gtk4::Label,
    shortcuts_box: gtk4::Box,
}

impl UiState {
    fn selected_window(&self) -> Option<WindowInfo> {
        if let Some(addr) = &self.pinned_window_address
            && let Some(found) = self
                .context
                .workspace_windows
                .iter()
                .find(|w| &w.address == addr)
        {
            return Some(found.clone());
        }
        self.context
            .active_window
            .clone()
            .or_else(|| self.context.workspace_windows.first().cloned())
    }

    fn monitor_for_window(&self, win: Option<&WindowInfo>) -> Option<MonitorInfo> {
        if let Some(w) = win
            && let Some(mid) = w.monitor_id
            && let Some(m) = self.context.monitors.iter().find(|m| m.id == mid)
        {
            return Some(m.clone());
        }
        self.context
            .focused_monitor
            .clone()
            .or_else(|| self.context.monitors.first().cloned())
    }

    fn cycle_target_window(&mut self) {
        if self.share.running() {
            return;
        }
        if matches!(self.share, Share::Ended) {
            self.share = Share::Region;
            self.status_notice =
                Some("Region mode: overlapping windows can appear in scans.".into());
            self.sync_widgets();
            return;
        }
        let wins = &self.context.workspace_windows;
        if wins.is_empty() {
            self.pinned_window_address = None;
            self.sync_widgets();
            return;
        }

        let next_pin = match &self.pinned_window_address {
            None => Some(wins[0].address.clone()),
            Some(curr) => {
                if let Some(idx) = wins.iter().position(|w| &w.address == curr) {
                    if idx + 1 < wins.len() {
                        Some(wins[idx + 1].address.clone())
                    } else {
                        // Wrap back to Auto-Focus mode
                        None
                    }
                } else {
                    Some(wins[0].address.clone())
                }
            }
        };

        self.pinned_window_address = next_pin;
        self.session.clear_annotations();
        self.status_notice = None;
        self.check_shield();
        self.sync_widgets();
    }

    fn toggle_pause(&mut self) {
        if self.session.state().phase == SessionPhase::Paused {
            if self.context_stale {
                return;
            }
            self.check_shield();
            let win = self.selected_window();
            match self.session.resume(win.as_ref()) {
                Resume::Rescan(query) => return self.execute_grounded_query(&query),
                Resume::Restored => self.status_notice = None,
                Resume::Unavailable => {
                    self.status_notice =
                        Some("Return to the original window before resuming.".into())
                }
            }
        } else if self.session.pause() {
            self.status_notice = None;
        }
        self.sync_widgets();
    }

    fn trace_desktop(&self, reason: diagnostics::Code) {
        if self.click_armed() || self.targets.busy() || self.session.pointer_pending() {
            diagnostics::emit(diagnostics::Event::Desktop { reason });
        }
    }

    fn desktop_changed(&mut self) {
        self.disarm_click(diagnostics::Code::DesktopEvent);
        if self.session.pointer_pending() {
            self.status_notice = Some(POINTER_INTERRUPTED.into());
        }
        self.session.invalidate_desktop();
    }

    fn apply_context(&mut self, next_ctx: DesktopContext) {
        if self.context_stale
            && self.session.goal().is_none()
            && self.status_notice.as_deref() != Some(POINTER_INTERRUPTED)
        {
            self.status_notice = None;
        }
        self.context_stale = false;
        let corner_rounding = next_ctx.corner_rounding;
        let previous = self.selected_window();
        let monitors_changed = self.context.monitors != next_ctx.monitors;
        self.context = next_ctx;
        if monitors_changed || previous != self.selected_window() {
            self.trace_desktop(diagnostics::Code::ContextChanged);
            self.desktop_changed();
        }

        // Clear stale pin if that window closed.
        if let Some(addr) = &self.pinned_window_address
            && !self
                .context
                .workspace_windows
                .iter()
                .any(|w| &w.address == addr)
        {
            self.pinned_window_address = None;
        }

        self.check_shield();
        let next_theme = OmarchyTheme::load_from_path_or_default(None, corner_rounding);
        if next_theme != self.theme {
            self.css_provider.load_from_string(&next_theme.to_gtk_css());
            self.overlay.update_theme(next_theme.clone());
            self.theme = next_theme;
        }

        self.sync_widgets();
    }

    fn check_shield(&mut self) {
        let selected = self.selected_window();
        let verdict = self
            .context
            .active_window
            .iter()
            .chain(selected.iter())
            .map(|win| self.shield.evaluate_window(win))
            .find(|v| !v.is_allowed())
            .unwrap_or(waypilot_core::policy::ShieldVerdict::Allowed);
        if !verdict.is_allowed() {
            self.stop_share();
        }
        self.session.apply_shield(verdict);
    }

    /// Runs live grounded UI inspection on the target window (or loaded screenshot),
    /// placing reticles ONLY on controls that actually exist on screen.
    fn execute_grounded_query(&mut self, query: &str) {
        if self.context_stale {
            return;
        }
        self.check_shield();
        if matches!(
            self.session.state().phase,
            SessionPhase::ShieldPaused { .. }
        ) {
            self.sync_widgets();
            return;
        }

        self.status_notice = None;
        if self.share.running() {
            return self.scan_shared(query);
        }
        if matches!(self.share, Share::Ended)
            && self.session.state().loaded_screenshot_path.is_none()
        {
            self.status_notice =
                Some("Share a window or explicitly select region mode first.".into());
            self.sync_widgets();
            return;
        }
        let target_win = self.selected_window();
        let target_mon = self.monitor_for_window(target_win.as_ref());

        // Hide existing overlay rings before capture so they never contaminate OCR!
        self.overlay.set_annotations(Vec::new());
        if let Some(mon) = &target_mon {
            self.overlay.pin_to_monitor(&mon.name);
        }

        // 1. Explicit `--demo` mode (offline headless synthetic mode only).
        if self.force_demo || self.context.demo_mode {
            let mon_size = target_mon
                .as_ref()
                .map(|m| {
                    let b = m.logical_bounds();
                    (b.width, b.height)
                })
                .unwrap_or((1920.0, 1080.0));
            self.session
                .show_demo(synthetic_guidance_plan(query, mon_size));
            self.sync_widgets();
            return;
        }

        // 2. If user loaded a local screenshot file via Ctrl+O, ground asynchronously against that image.
        if let (Some(shot_path), Some(mon)) = (
            self.session.state().loaded_screenshot_path.clone(),
            target_mon.clone(),
        ) {
            let bounds = target_win
                .as_ref()
                .map(|w| w.bounds)
                .unwrap_or_else(|| mon.logical_bounds());
            self.session
                .inspect_png(query.into(), shot_path.into(), bounds, mon);
            self.sync_widgets();
            return;
        }

        // 3. Live Wayland window capture + parallel tiled Tesseract grounding on background worker.
        let (Some(win), Some(mon)) = (target_win, target_mon) else {
            self.status_notice = Some(
                "No open application window on this workspace to inspect. Open an app or load a screenshot (Ctrl+O)."
                    .into(),
            );
            self.sync_widgets();
            return;
        };

        let request = waypilot_runtime::LocalRequest::parse(query);
        let notice = match request.label(&win.app_id) {
            Err(reason) => Some(reason.to_owned()),
            Ok(_)
                if !self.pointer_enabled()
                    && !matches!(request, waypilot_runtime::LocalRequest::Locate(_)) =>
            {
                let hint = if self.pointer.is_some() {
                    "Choose Local pointer, then press Enter to review this task. Your request stays in the box. No input sent."
                } else {
                    "Local pointer unavailable. Run waypilot doctor or share a window for guidance."
                };
                Some(hint.to_owned())
            }
            _ => None,
        };
        if let Some(message) = notice {
            self.session.clear_annotations();
            self.status_notice = Some(message);
            self.sync_widgets();
            return;
        }
        let hud_exclusion = self.dock.exclusion(mon.logical_bounds());

        if self.pointer_enabled() {
            self.session
                .inspect_pointer_region(query.into(), win, mon, hud_exclusion);
        } else {
            self.session
                .inspect_live(query.into(), win, mon, hud_exclusion);
        }
        self.sync_widgets();
    }

    fn trigger_emergency_stop(&mut self) {
        self.stop_share();
        self.session.emergency_stop();
        self.status_notice = None;
        self.sync_widgets();
    }

    fn sync_widgets(&mut self) {
        self.render_share();
        self.render_walkthrough();
        self.dock.sharing(self.share.running());
        // 1. Status dot & compact state chip
        for cls in ["wp-dot-idle", "wp-dot-guiding", "wp-dot-paused"] {
            self.status_dot.remove_css_class(cls);
        }
        for cls in ["wp-state-chip-guiding", "wp-state-chip-urgent"] {
            self.phase_chip.remove_css_class(cls);
        }

        let session = self.session.state();
        let paused = session.phase == SessionPhase::Paused;
        self.pause_btn
            .set_visible(paused || session.phase == SessionPhase::Guiding);
        self.pause_btn.set_sensitive(!paused || !self.context_stale);
        self.pause_btn
            .set_label(if paused { "Resume" } else { "Pause" });
        match &session.phase {
            SessionPhase::Paused => {
                self.status_dot.add_css_class("wp-dot-paused");
                self.phase_chip.set_text("PAUSED");
            }
            SessionPhase::Guiding => {
                self.status_dot.add_css_class("wp-dot-guiding");
                self.phase_chip.add_css_class("wp-state-chip-guiding");
                self.phase_chip.set_text(
                    if session.mode == waypilot_core::session::OperatingMode::SupervisedInteraction
                    {
                        "ACTING"
                    } else if self.session.mode() == waypilot_runtime::Mode::Continuous {
                        if self.codex {
                            "AUTO · CLOUD"
                        } else {
                            "AUTO · LOCAL"
                        }
                    } else if self.session.mode() == waypilot_runtime::Mode::Assisted {
                        "ASSISTED"
                    } else if self.session.watching() {
                        "WATCHING"
                    } else if self.session.goal().is_some() && self.status_notice.is_some() {
                        "CHECK HUD"
                    } else {
                        "GUIDING"
                    },
                );
            }
            SessionPhase::ShieldPaused { .. } => {
                self.status_dot.add_css_class("wp-dot-paused");
                self.phase_chip.add_css_class("wp-state-chip-urgent");
                self.phase_chip.set_text("SHIELD");
            }
            SessionPhase::Stopped => {
                self.status_dot.add_css_class("wp-dot-paused");
                self.phase_chip.add_css_class("wp-state-chip-urgent");
                self.phase_chip.set_text("STOPPED");
            }
            SessionPhase::Thinking => {
                self.status_dot.add_css_class("wp-dot-idle");
                self.phase_chip.set_text(if self.session.pointer_pending() {
                    "RUNNING"
                } else if self.session.pending_model().is_some() {
                    if self.session.mode() == waypilot_runtime::Mode::Continuous {
                        if self.codex {
                            if self.session.preview_caption().is_some()
                                && !self.session.awaiting_approval()
                            {
                                "CLOUD · SENDING"
                            } else {
                                "AUTO · CHECKING"
                            }
                        } else {
                            "AUTO · LOCAL"
                        }
                    } else if self.session.awaiting_approval() {
                        "REVIEW"
                    } else if self.session.retaking() {
                        "RETAKING"
                    } else if self.codex {
                        "CLOUD"
                    } else {
                        "OLLAMA"
                    }
                } else {
                    "SCANNING"
                });
            }
            SessionPhase::Sharing => {
                self.status_dot.add_css_class("wp-dot-guiding");
                self.phase_chip.set_text("SHARING");
            }
            SessionPhase::Idle => {
                self.status_dot.add_css_class("wp-dot-idle");
                self.phase_chip.set_text(if self.pointer_enabled() {
                    "POINTER · LOCAL"
                } else {
                    "READY"
                });
            }
        }

        // 2. Interactive target window selector button
        let pin_prefix = if self.pinned_window_address.is_some() {
            "󰐃 "
        } else {
            "󰖯 "
        };
        let target_label = match self.selected_window() {
            Some(win) => {
                let short_app = win.app_id.rsplit('.').next().unwrap_or(&win.app_id);
                let title_part = if win.title.trim().is_empty() {
                    String::new()
                } else {
                    format!(" · {}", truncate_str(win.title.trim(), 22))
                };
                format!("{pin_prefix}{short_app}{title_part} ▾")
            }
            None => "󰖯 No target window ▾".into(),
        };
        self.target_btn.set_label(match self.share {
            Share::Ended => "Use region mode",
            Share::Active(..) => "Portal window",
            Share::Selecting(_) | Share::Closing => "Window sharing…",
            Share::Region if self.context_stale => "Updating desktop…",
            Share::Region => &target_label,
        });
        self.target_btn
            .set_sensitive(!self.context_stale && !self.share.running());

        // 3. Progressive disclosure drawer: ONLY visible when there is active output!
        let mut show_drawer = false;
        match &session.phase {
            SessionPhase::Paused => {
                show_drawer = true;
                self.guidance_summary.set_text("Guidance paused");
                self.step_detail_label
                    .set_text(self.status_notice.as_deref().unwrap_or(
                        "Press Resume or Ctrl+P to continue. Region targets are scanned again.",
                    ));
                self.step_nav_box.set_visible(false);
            }
            SessionPhase::Sharing => {
                show_drawer = true;
                if self.codex {
                    self.guidance_summary.set_text("Window shared · ChatGPT");
                    self.step_detail_label.set_text(
                        self.status_notice.as_deref().unwrap_or(
                            "Choose Preview request to check what will be sent to OpenAI.",
                        ),
                    );
                } else if let Some(model) = &self.ollama_model {
                    self.guidance_summary
                        .set_text(&format!("Sharing one window · Local Ollama · {model}"));
                    self.step_detail_label.set_text(self.status_notice.as_deref().unwrap_or("Ask sends the current shared frame and labels to local Ollama. Scan UI uses OCR only."));
                } else {
                    self.guidance_summary
                        .set_text("Sharing one window · local OCR");
                    self.step_detail_label.set_text(self.status_notice.as_deref().unwrap_or("Press Scan UI or enter a label. Results refer to the shared frame, not the focused app."));
                }
                self.step_nav_box.set_visible(false);
            }
            SessionPhase::ShieldPaused { reason } => {
                show_drawer = true;
                self.guidance_summary
                    .set_text("󰒃 Sensitive Window Auto-Shield Active");
                self.step_detail_label.set_text(reason);
                self.step_nav_box.set_visible(false);
            }
            SessionPhase::Stopped => {
                show_drawer = true;
                self.guidance_summary
                    .set_text("Emergency Stop — overlays cleared.");
                self.step_detail_label
                    .set_text("Enter a new query or press Scan (Ctrl+D) when ready.");
                self.step_nav_box.set_visible(false);
            }
            SessionPhase::Thinking => {
                show_drawer = true;
                if self.session.pointer_pending() {
                    self.guidance_summary.set_text(
                        self.status_notice
                            .as_deref()
                            .unwrap_or("Starting approved task · checking the window"),
                    );
                    self.step_detail_label
                        .set_text("Checking each target and result. Move the mouse or press Esc here to stop.");
                } else if self.session.mode() == waypilot_runtime::Mode::Continuous {
                    self.guidance_summary.set_text(if self.codex {
                        "Automatic request · OpenAI via Codex"
                    } else {
                        "Automatic request · local Ollama"
                    });
                    self.step_detail_label.set_text("Checking the changed window. Stop auto cancels this request and returns to Manual.");
                } else if self.session.awaiting_approval() {
                    self.guidance_summary
                        .set_text("Review before sending to OpenAI");
                    self.step_detail_label.set_text(
                        self.session
                            .preview_caption()
                            .unwrap_or("Review the marked frame before sending."),
                    );
                } else if self.session.retaking() {
                    self.guidance_summary
                        .set_text("Retaking locally in 3 seconds…");
                    self.step_detail_label.set_text("Return to the shared app and open the menu now. Nothing is sent until you approve.");
                } else if let Some(model) = self.session.pending_model() {
                    self.guidance_summary.set_text(model);
                    self.step_detail_label.set_text(
                        "Analyzing the shared frame… Esc cancels the request and stops sharing.",
                    );
                } else {
                    self.guidance_summary
                        .set_text("Scanning target window controls locally…");
                    self.step_detail_label
                        .set_text("Looking for controls locally (press Esc anytime to cancel).");
                }
                self.step_nav_box.set_visible(false);
            }
            _ => {
                if let Some(plan) = &session.active_plan {
                    show_drawer = true;
                    self.guidance_summary.set_text(&plan.summary);
                    if let Some(step) = plan.steps.get(session.current_step_idx) {
                        if self.session.goal().is_some() {
                            self.guidance_summary.set_text(&step.instruction);
                            self.step_detail_label
                                .set_text(self.status_notice.as_deref().unwrap_or(&plan.summary));
                        } else {
                            let note = self.status_notice.as_deref().unwrap_or(&step.rationale);
                            self.step_detail_label
                                .set_text(&format!("{}  —  {}", step.instruction, note));
                        }
                        self.prev_btn.set_sensitive(session.current_step_idx > 0);
                        self.next_btn
                            .set_sensitive(session.current_step_idx + 1 < plan.steps.len());
                        self.step_counter_label.set_text(&format!(
                            "{} / {}",
                            session.current_step_idx + 1,
                            plan.steps.len()
                        ));
                        self.step_nav_box
                            .set_visible(self.session.goal().is_none() || plan.steps.len() > 1);
                    } else {
                        if plan.provider_label == "local/wordcraft" {
                            self.phase_chip.set_text("TASK ENDED");
                            self.step_detail_label.set_text(
                                "No more input will be sent. Press Review for a new task.",
                            );
                            self.pause_btn.set_visible(false);
                        } else {
                            self.step_detail_label.set_text("Tip: Click the target chip above (or press Ctrl+Tab) to switch target windows, or refine your search term.");
                        }
                        self.step_nav_box.set_visible(false);
                    }
                } else if let Some(notice) = &self.status_notice {
                    show_drawer = true;
                    self.guidance_summary.set_text(notice);
                    self.step_detail_label.set_text("");
                    self.step_nav_box.set_visible(false);
                }
            }
        }
        self.drawer_revealer_box.set_visible(show_drawer);

        // 4. Optional ephemeral local screenshot preview
        if let Some(path) = &session.loaded_screenshot_path {
            self.screenshot_name_label
                .set_text(&format!("󰄀 Ephemeral shot: {path}"));
            self.screenshot_box.set_visible(true);
        } else {
            self.screenshot_picture.set_paintable(gdk::Paintable::NONE);
            self.screenshot_box.set_visible(false);
        }

        // 5. Update 100% click-through reticle overlay
        let mut active_anns = session.current_annotations().to_vec();
        if let Some(cue) = self.render_targets() {
            active_anns.push(cue);
        }
        self.render_agent(&mut active_anns);
        self.render_pointer(&mut active_anns);
        self.render_task_status();
        self.render_layout();
        self.overlay.set_annotations(active_anns);
    }
}

fn truncate_str(input: &str, max_chars: usize) -> String {
    let mut chars = input.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub fn run_gui(options: GuiLaunchOptions) -> i32 {
    let app = gtk4::Application::builder()
        .application_id("org.waypilot.Waypilot")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    app.connect_activate(move |app| {
        build_ui(app, options.clone());
    });

    let exit_code = app.run_with_args::<&str>(&[]);
    let _ = fs::remove_file(control_socket_path());
    exit_code.into()
}

fn build_ui(app: &gtk4::Application, options: GuiLaunchOptions) -> Rc<RefCell<UiState>> {
    let initial_ctx = if options.force_demo {
        synthetic_desktop_context()
    } else {
        query_live_desktop_context().unwrap_or_else(|_| synthetic_desktop_context())
    };
    let initial_theme = OmarchyTheme::load_from_path_or_default(None, initial_ctx.corner_rounding);

    let css_provider = gtk4::CssProvider::new();
    css_provider.load_from_string(&initial_theme.to_gtk_css());
    if let Some(display) = gdk::Display::default() {
        gtk4::style_context_add_provider_for_display(
            &display,
            &css_provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let overlay = AnnotationOverlay::new(app, initial_theme.clone());

    let pill_win = gtk4::ApplicationWindow::builder()
        .application(app)
        .title("Waypilot")
        .decorated(false)
        .resizable(false)
        .default_width(580)
        .build();
    pill_win.add_css_class("waypilot-pill");

    let anchored = layer_shell::init_window(&pill_win, Layer::Top, "waypilot-pill");
    if anchored {
        layer_shell::set_keyboard_mode(&pill_win, KeyboardMode::OnDemand);
    }

    let shell = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    shell.add_css_class("wp-shell");

    // ── Row 1: Compact Omarchy Telemetry Strip ─────────────────────────────
    let top_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);

    let status_dot = gtk4::Label::new(Some("●"));
    status_dot.add_css_class("wp-dot-idle");

    let wordmark = gtk4::Label::new(Some("WAYPILOT"));
    wordmark.add_css_class("wp-wordmark");

    let phase_chip = gtk4::Label::new(Some("READY"));
    phase_chip.add_css_class("wp-state-chip");

    let target_btn = gtk4::Button::with_label("󰖯 Target ▾");
    target_btn.add_css_class("wp-target-btn");
    target_btn.set_tooltip_text(Some(
        "Click (or press Ctrl+Tab) to cycle & pin target workspace window",
    ));

    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);

    let scan_btn = gtk4::Button::with_label("Scan UI");
    scan_btn.add_css_class("wp-ghost-btn");
    scan_btn.set_tooltip_text(Some(
        "Scan shared pixels, or inspect the selected region using OCR and accessibility labels (Ctrl+D)",
    ));

    let shot_btn = gtk4::Button::with_label("Open screenshot");
    shot_btn.add_css_class("wp-ghost-btn");
    shot_btn.set_tooltip_text(Some("Inspect a local screenshot via portal (Ctrl+O)"));

    let help_btn = gtk4::Button::with_label("Shortcuts");
    help_btn.add_css_class("wp-ghost-btn");
    help_btn.set_tooltip_text(Some("Toggle keyboard shortcut bar (? or F1)"));

    let stop_btn = gtk4::Button::with_label("Stop · Esc");
    stop_btn.add_css_class("wp-stop-btn");
    stop_btn.set_tooltip_text(Some(
        "Emergency Stop: clear overlays & revoke session (Esc)",
    ));

    let quit_btn = gtk4::Button::with_label("×");
    quit_btn.add_css_class("wp-ghost-btn");
    quit_btn.set_tooltip_text(Some("Quit Waypilot (Ctrl+Q)"));

    top_row.append(&status_dot);
    top_row.append(&wordmark);
    top_row.append(&phase_chip);
    let layout = layout::Layout::new(&target_btn);
    top_row.append(&spacer);
    top_row.append(&layout.more);
    let utilities = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    for button in [&scan_btn, &shot_btn, &help_btn] {
        utilities.append(button);
    }
    layout.tools.append(&utilities);
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let mut dock = dock::Controls::new(
        &pill_win,
        anchored,
        &top_row,
        &wordmark,
        vec![
            layout.more.clone().upcast(),
            quit_btn.clone().upcast(),
            body.clone().upcast(),
        ],
    );
    // Keep the ribbon visible during the first local pointer lookup.
    if anchored && options.virtual_pointer {
        dock.change(true, false);
    }
    top_row.append(&stop_btn);
    top_row.append(&quit_btn);

    // ── Row 2: Integrated Monospace Command Prompt ─────────────────────────
    let prompt_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    prompt_bar.add_css_class("wp-prompt-bar");

    let entry = gtk4::Entry::builder()
        .placeholder_text("Locate button, menu, or text on screen (Enter to scan)…")
        .hexpand(true)
        .build();
    entry.add_css_class("wp-entry");

    let locate_btn = gtk4::Button::with_label("Locate ↵");
    locate_btn.add_css_class("wp-action-btn");

    prompt_bar.append(&entry);
    prompt_bar.append(&locate_btn);
    let share_btn = gtk4::Button::with_label("Share window");
    share_btn.set_visible(!options.force_demo && !options.virtual_pointer);
    share_btn.set_tooltip_text(Some(
        "Share one window via PipeWire. Scan UI reads the latest frame locally.",
    ));
    prompt_bar.append(&share_btn);

    // ── Row 3: Progressive Disclosure Results Drawer (Hidden when idle!) ───
    let drawer_revealer_box = gtk4::Box::new(gtk4::Orientation::Vertical, 5);
    let divider = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    divider.add_css_class("wp-divider");

    let guidance_summary = gtk4::Label::new(None);
    guidance_summary.add_css_class("wp-drawer-summary");
    guidance_summary.set_xalign(0.0);
    guidance_summary.set_wrap(true);
    guidance_summary.set_max_width_chars(68);

    let step_detail_label = gtk4::Label::new(None);
    step_detail_label.add_css_class("wp-drawer-detail");
    step_detail_label.set_xalign(0.0);
    step_detail_label.set_wrap(true);
    step_detail_label.set_max_width_chars(72);

    let step_nav_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let step_counter_label = gtk4::Label::new(Some("1 / 1"));
    step_counter_label.add_css_class("wp-keycap");

    let prev_btn = gtk4::Button::with_label("← Prev");
    prev_btn.add_css_class("wp-ghost-btn");
    let next_btn = gtk4::Button::with_label("Next →");
    next_btn.set_tooltip_text(Some(
        "Next instruction from the same snapshot. Use Continue to check a new frame.",
    ));
    next_btn.add_css_class("wp-action-btn");
    let clear_ann_btn = gtk4::Button::with_label("Clear");
    clear_ann_btn.add_css_class("wp-ghost-btn");

    step_nav_box.append(&step_counter_label);
    step_nav_box.append(&prev_btn);
    step_nav_box.append(&next_btn);
    step_nav_box.append(&clear_ann_btn);
    step_nav_box.set_visible(false);

    drawer_revealer_box.append(&divider);
    drawer_revealer_box.append(&guidance_summary);
    drawer_revealer_box.append(&step_detail_label);
    let targets = targets::TargetPanel::new(&drawer_revealer_box);
    let pointer = (!options.force_demo && anchored && waypilot_hyprland::pointer::advertised())
        .then(|| pointer::Panel::new(&drawer_revealer_box, &body, options.virtual_pointer));
    if options.virtual_pointer && pointer.is_none() {
        let note = gtk4::Label::new(Some(
            "Pointer unavailable · guidance only. Check waypilot doctor.",
        ));
        note.add_css_class("wp-drawer-detail");
        body.append(&note);
    }
    drawer_revealer_box.append(&step_nav_box);
    let pause_btn = gtk4::Button::with_label("Pause");
    pause_btn.add_css_class("wp-ghost-btn");
    pause_btn.set_halign(gtk4::Align::Start);
    drawer_revealer_box.append(&pause_btn);
    drawer_revealer_box.set_visible(false);

    // ── Optional Ephemeral Screenshot Preview ──────────────────────────────
    let screenshot_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let shot_div = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    shot_div.add_css_class("wp-divider");
    let shot_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let screenshot_name_label = gtk4::Label::new(None);
    screenshot_name_label.add_css_class("wp-drawer-detail");
    screenshot_name_label.set_hexpand(true);
    screenshot_name_label.set_xalign(0.0);
    screenshot_name_label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);

    let clear_shot_btn = gtk4::Button::with_label("Unload");
    clear_shot_btn.add_css_class("wp-ghost-btn");
    shot_header.append(&screenshot_name_label);
    shot_header.append(&clear_shot_btn);

    let screenshot_picture = gtk4::Picture::builder()
        .content_fit(gtk4::ContentFit::Contain)
        .height_request(120)
        .build();
    screenshot_box.append(&shot_div);
    screenshot_box.append(&shot_header);
    screenshot_box.append(&screenshot_picture);
    screenshot_box.set_visible(false);

    // ── Compact Keycaps Reference Bar (`?` or `F1`) ────────────────────────
    let shortcuts_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let key_div = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    key_div.add_css_class("wp-divider");
    let shortcuts_label = gtk4::Label::new(Some(
        "Ctrl+M Tuck/Restore  ·  Ctrl+Shift+M Move  ·  Esc Stop & Clear\nEnter Locate  ·  Ctrl+D Scan UI  ·  Ctrl+P Pause/Resume\nCtrl+Tab Switch Window  ·  Ctrl+O Load Shot  ·  Ctrl+Q Quit",
    ));
    shortcuts_label.add_css_class("wp-drawer-detail");
    shortcuts_label.set_xalign(0.0);
    shortcuts_box.append(&key_div);
    shortcuts_box.append(&shortcuts_label);
    shortcuts_box.set_visible(false);

    shell.append(&top_row);
    shell.append(&body);
    body.prepend(&prompt_bar);
    body.prepend(&layout.source);
    body.append(&layout.tools);
    let cloud_preview = gtk4::Picture::builder()
        .height_request(160)
        .can_shrink(true)
        .visible(false)
        .build();
    body.append(&cloud_preview);
    let walkthrough = walkthrough::Panel::new(&drawer_revealer_box, &body);
    // When no Ollama model is configured, the only selectable inference
    // provider is ChatGPT. Its consent card must always name OpenAI.
    let auto = automation::Controls::new(&drawer_revealer_box, options.ollama_model.is_none());
    let cloud_consent =
        gtk4::Button::with_label("Send this frame, labels and question to OpenAI once");
    cloud_consent.set_visible(false);
    let retake = gtk4::Button::with_label("Retake in 3s");
    retake.set_tooltip_text(Some(
        "Discard this preview and capture the same shared window again after three seconds",
    ));
    retake.set_visible(false);
    let approval_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    cloud_consent.set_hexpand(true);
    approval_row.append(&retake);
    approval_row.append(&cloud_consent);
    body.append(&drawer_revealer_box);
    body.append(&approval_row);
    body.append(&screenshot_box);
    body.append(&shortcuts_box);
    pill_win.set_child(Some(&shell));

    let state = Rc::new(RefCell::new(UiState {
        session: Runtime::default(),
        layout,
        dock,
        share: Share::default(),
        share_btn: share_btn.clone(),
        ollama_model: options.ollama_model.clone(),
        codex: options.codex,
        cloud_consent: cloud_consent.clone(),
        retake: retake.clone(),
        cloud_preview,
        locate_btn: locate_btn.clone(),
        entry: entry.clone(),
        shield: SensitiveShield::default(),
        context_stale: !options.force_demo && initial_ctx.demo_mode,
        context: initial_ctx,
        refresh: Refresh::default(),
        pause_btn: pause_btn.clone(),
        pinned_window_address: None,
        force_demo: options.force_demo,
        status_notice: None,
        theme: initial_theme,
        css_provider,
        overlay: overlay.clone(),
        status_dot,
        phase_chip,
        target_btn: target_btn.clone(),
        drawer_revealer_box,
        guidance_summary,
        step_detail_label,
        step_nav_box,
        prev_btn: prev_btn.clone(),
        next_btn: next_btn.clone(),
        walkthrough,
        auto,
        targets,
        pointer,
        step_counter_label,
        screenshot_box,
        screenshot_picture,
        screenshot_name_label,
        shortcuts_box,
    }));

    UiState::connect_layout(&state);
    dock::connect(&state, &pill_win);
    if !options.force_demo {
        shortcuts::install(&state);
    }
    UiState::connect_lookup(&state);
    UiState::connect_pointer(&state);
    UiState::connect_walkthrough(&state);
    UiState::connect_automation(&state);
    state.borrow_mut().check_shield();
    state.borrow_mut().sync_widgets();
    let st = Rc::clone(&state);
    for (button, control) in [
        (&pause_btn, Hud::PauseResume),
        (&retake, Hud::Retake),
        (&cloud_consent, Hud::CloudConsent),
        (&target_btn, Hud::CycleTarget),
        (&locate_btn, Hud::Primary),
        (&stop_btn, Hud::Stop),
        (&prev_btn, Hud::Previous),
        (&next_btn, Hud::Next),
        (&clear_ann_btn, Hud::Clear),
        (&help_btn, Hud::Help),
        (&clear_shot_btn, Hud::ClearScreenshot),
        (&shot_btn, Hud::LoadScreenshot),
        (&quit_btn, Hud::Quit),
    ] {
        trace_button(button, control);
    }
    pause_btn.connect_clicked(move |_| st.borrow_mut().toggle_pause());
    let shutdown = Rc::clone(&state);
    app.connect_shutdown(move |_| {
        let mut s = shutdown.borrow_mut();
        s.stop_share();
        s.session.emergency_stop();
    });
    let st = Rc::clone(&state);
    share_btn.connect_clicked(move |_| {
        hud(match st.borrow().share {
            Share::Active(..) => Hud::StopSharing,
            Share::Selecting(_) => Hud::CancelPicker,
            _ => Hud::Share,
        });
        UiState::toggle_share(&st);
    });
    let st = Rc::clone(&state);
    retake.connect_clicked(move |_| {
        let mut s = st.borrow_mut();
        if !s.context_stale && s.session.awaiting_approval() {
            s.ask_window(waypilot_runtime::Prompt::Retake);
        }
    });
    let st = Rc::clone(&state);
    cloud_consent.connect_clicked(move |_| {
        let mut s = st.borrow_mut();
        s.check_shield();
        if !s.context_stale && matches!(s.share, Share::Active(..)) {
            s.arm_named_click();
            s.session.approve_preview();
        }
        s.sync_widgets();
    });

    if options.auto_start_demo_overlay {
        let st = Rc::clone(&state);
        // Delay slightly so layer-shell maps cleanly before initial live window scan.
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            let mut s = st.borrow_mut();
            if s.session.state().generation() == 0 {
                s.execute_grounded_query("");
            }
        });
    }

    // Wire actions
    {
        let st = Rc::clone(&state);
        target_btn.connect_clicked(move |_| {
            st.borrow_mut().cycle_target_window();
        });
    }
    {
        let st = Rc::clone(&state);
        let entry_ref = entry.clone();
        locate_btn.connect_clicked(move |_| {
            let text = entry_ref.text();
            UiState::submit(&st, &text);
        });
    }
    {
        let st = Rc::clone(&state);
        entry.connect_activate(move |e| {
            hud(Hud::Enter);
            let text = e.text();
            UiState::submit(&st, &text);
        });
    }
    {
        let st = Rc::clone(&state);
        scan_btn.connect_clicked(move |_| {
            hud(Hud::ScanUi);
            diagnostics::emit(diagnostics::Event::Scan {
                entry_nonempty: !st.borrow().entry.text().is_empty(),
            });
            st.borrow_mut().execute_grounded_query("");
        });
    }
    {
        let st = Rc::clone(&state);
        stop_btn.connect_clicked(move |_| {
            st.borrow_mut().trigger_emergency_stop();
        });
    }
    {
        let st = Rc::clone(&state);
        prev_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.session.prev_step() {
                s.sync_widgets();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        next_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            if s.session.next_step() {
                s.sync_widgets();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        clear_ann_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.session.clear_annotations();
            s.status_notice = None;
            s.sync_widgets();
        });
    }
    {
        let st = Rc::clone(&state);
        help_btn.connect_clicked(move |_| {
            let s = st.borrow();
            s.shortcuts_box.set_visible(!s.shortcuts_box.is_visible());
        });
    }
    {
        let st = Rc::clone(&state);
        clear_shot_btn.connect_clicked(move |_| {
            let mut s = st.borrow_mut();
            s.session.set_screenshot(None);
            s.sync_widgets();
        });
    }
    {
        let st = Rc::clone(&state);
        let win_ref = pill_win.clone();
        shot_btn.connect_clicked(move |_| {
            open_screenshot_via_portal(&win_ref, Rc::clone(&st));
        });
    }
    {
        let win_ref = pill_win.clone();
        let ov_ref = overlay.clone();
        quit_btn.connect_clicked(move |_| {
            ov_ref.close();
            win_ref.close();
        });
    }

    // Keyboard controller (`Esc`, `Ctrl+D`, `Ctrl+Tab`, `Ctrl+O`, `?` / `F1`, `Ctrl+Q`)
    // Yield a running route before handling any other HUD keyboard command.
    let yield_keys = gtk4::EventControllerKey::new();
    yield_keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let weak = Rc::downgrade(&state);
    yield_keys.connect_key_pressed(move |_, _, _, _| {
        if let Some(st) = weak.upgrade() {
            let mut s = st.borrow_mut();
            s.key_interrupt_click();
            if s.session.pointer_pending() {
                s.session.clear_annotations();
                s.status_notice = Some("Pointer request interrupted.".into());
                s.sync_widgets();
            } else if s.session.state().mode
                == waypilot_core::session::OperatingMode::SupervisedInteraction
            {
                s.cancel_navigation();
            }
        }
        glib::Propagation::Proceed
    });
    pill_win.add_controller(yield_keys);
    let key_ctrl = gtk4::EventControllerKey::new();
    {
        let st = Rc::clone(&state);
        let win_ref = pill_win.clone();
        let ov_ref = overlay;
        let entry_ref = entry;
        key_ctrl.connect_key_pressed(move |_, key, _code, mods| {
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            if key == gdk::Key::Escape {
                st.borrow_mut().trigger_emergency_stop();
                return glib::Propagation::Stop;
            }
            if ctrl && (key == gdk::Key::q || key == gdk::Key::Q) {
                ov_ref.close();
                win_ref.close();
                return glib::Propagation::Stop;
            }
            if ctrl && matches!(key, gdk::Key::p | gdk::Key::P) {
                st.borrow_mut().toggle_pause();
                return glib::Propagation::Stop;
            }
            if ctrl && key == gdk::Key::Tab {
                st.borrow_mut().cycle_target_window();
                return glib::Propagation::Stop;
            }
            if ctrl && (key == gdk::Key::d || key == gdk::Key::D) {
                hud(Hud::ScanShortcut);
                let mut s = st.borrow_mut();
                if s.session.state().active_plan.is_some() {
                    s.session.clear_annotations();
                    s.status_notice = None;
                    s.sync_widgets();
                } else {
                    let q = entry_ref.text();
                    s.trace_submission(&q, true);
                    s.execute_grounded_query(&q);
                }
                return glib::Propagation::Stop;
            }
            if ctrl && (key == gdk::Key::o || key == gdk::Key::O) {
                open_screenshot_via_portal(&win_ref, Rc::clone(&st));
                return glib::Propagation::Stop;
            }
            if key == gdk::Key::F1 || (key == gdk::Key::question && !entry_ref.has_focus()) {
                let mut s = st.borrow_mut();
                let show = !s.shortcuts_box.is_visible();
                s.layout.more.set_active(true);
                s.sync_widgets();
                s.shortcuts_box.set_visible(show);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    pill_win.add_controller(key_ctrl);

    // Drain background OCR worker completions without ever blocking the GTK4 event loop.
    {
        let st = Rc::clone(&state);
        glib::timeout_add_local(Duration::from_millis(25), move || {
            let mut s = st.borrow_mut();
            s.poll_agent();
            s.poll_automation();
            s.poll_change();
            if let Some(png) = s.session.take_preview() {
                match gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)) {
                    Ok(texture) => s.cloud_preview.set_paintable(Some(&texture)),
                    Err(_) => {
                        s.session.clear_annotations();
                        s.status_notice = Some("Cannot display preview. Nothing sent.".into());
                    }
                }
                s.sync_widgets();
            }
            if let Some(message) = s.session.take_pointer_progress() {
                s.status_notice = Some(message);
                s.sync_widgets();
            }
            if let Some(result) = s.session.poll() {
                let run = s.take_named_click().filter(|_| result.is_ok());
                s.status_notice = result.err().map(|err| err.to_string());
                s.sync_widgets();
                drop(s);
                if let Some(armed) = run {
                    UiState::start_task(&st, Some(armed));
                }
            }
            glib::ControlFlow::Continue
        });
    }

    if !options.force_demo {
        let st = Rc::clone(&state);
        let mut events = waypilot_hyprland::events::subscribe();
        glib::spawn_future_local(async move {
            while let Some(change) = events.next().await {
                use diagnostics::Code;
                use waypilot_hyprland::events::DesktopChange;
                let invalidate = {
                    let s = st.borrow();
                    let invalidate = change.invalidates_targets(
                        s.context.active_window.as_ref().map(|w| w.address.as_str()),
                        s.selected_window().as_ref().map(|w| w.address.as_str()),
                    );
                    s.trace_desktop(match change {
                        DesktopChange::Title(None) => Code::UnknownTitle,
                        DesktopChange::Title(_) if !invalidate => Code::BackgroundTitle,
                        DesktopChange::Title(_) => Code::TargetTitle,
                        DesktopChange::Focus => Code::Focus,
                        DesktopChange::VerifySource => Code::VerifySource,
                        DesktopChange::Refresh => Code::LayoutChange,
                    });
                    invalidate
                };
                if change == DesktopChange::VerifySource {
                    st.borrow_mut().verify_shared_source();
                }
                request_refresh(&st, invalidate);
            }
        });
    }
    // Reconcile missed events and geometry changes not emitted by the compositor.
    let st = Rc::clone(&state);
    glib::timeout_add_local(Duration::from_millis(1200), move || {
        request_refresh(&st, false);
        glib::ControlFlow::Continue
    });

    // Out-of-band UNIX control socket (`waypilot stop` / `waypilot toggle-demo`)
    if let Some(rx) = spawn_control_listener() {
        let st = Rc::clone(&state);
        glib::timeout_add_local(Duration::from_millis(25), move || {
            while let Ok(cmd) = rx.try_recv() {
                let mut s = st.borrow_mut();
                match cmd {
                    ControlCommand::Stop | ControlCommand::ToggleHud | ControlCommand::Continue => {
                        s.shortcut(cmd)
                    }
                    ControlCommand::ToggleDemo => {
                        if s.session.state().active_plan.is_some() {
                            s.session.clear_annotations();
                            s.status_notice = None;
                            s.sync_widgets();
                        } else {
                            s.execute_grounded_query("");
                        }
                    }
                    ControlCommand::Ping => {}
                }
            }
            glib::ControlFlow::Continue
        });
    }

    pill_win.present();
    state
}

/// Invalidate immediately, then query off the GTK thread. A newer push event
/// makes an in-flight snapshot obsolete; never briefly render it on the way back.
fn request_refresh(state: &Rc<RefCell<UiState>>, invalidate: bool) {
    let mut s = state.borrow_mut();
    if s.force_demo {
        s.apply_context(synthetic_desktop_context());
        return;
    }
    if invalidate {
        s.context_stale = true;
        s.desktop_changed();
        s.sync_widgets();
    }
    if !s.refresh.request(invalidate) {
        return;
    }
    let state = Rc::clone(state);
    glib::spawn_future_local(async move {
        loop {
            let result = gio::spawn_blocking(query_live_desktop_context).await;
            let mut s = state.borrow_mut();
            if !s.refresh.accept_snapshot() {
                continue;
            }
            if let Ok(Ok(context)) = result {
                s.apply_context(context);
            } else {
                s.context_stale = true;
                s.session.invalidate_desktop();
                s.stop_share();
                s.status_notice = Some("Desktop unavailable. Waiting for Hyprland…".into());
                s.sync_widgets();
            }
            break;
        }
    });
}

fn open_screenshot_via_portal(parent: &gtk4::ApplicationWindow, state: Rc<RefCell<UiState>>) {
    if state.borrow().share.running() {
        return;
    }
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some("Images (PNG)"));
    filter.add_mime_type("image/png");

    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);

    let dialog = gtk4::FileDialog::builder()
        .title("Select Local PNG Screenshot for Grounded Inspection")
        .filters(&filters)
        .modal(true)
        .build();

    let generation = state.borrow().session.state().generation();
    dialog.open(Some(parent), gio::Cancellable::NONE, move |res| {
        if let Ok(file) = res
            && let Some(path) = file.path()
        {
            let mut st = state.borrow_mut();
            if st.share.running() || generation != st.session.state().generation() {
                return;
            }
            st.screenshot_picture.set_file(Some(&file));
            st.session.set_screenshot(Some(path.display().to_string()));
            st.execute_grounded_query("");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::Refresh;

    #[test]
    fn push_burst_supersedes_a_snapshot_but_needs_only_one_retry() {
        let mut refresh = Refresh::default();
        assert!(refresh.request(false));
        for _ in 0..10 {
            assert!(!refresh.request(true));
        }
        assert!(!refresh.request(false));
        assert!(!refresh.accept_snapshot());
        assert!(refresh.accept_snapshot());
        assert!(refresh.request(true));
    }

    #[test]
    fn slow_refresh_is_not_starved_by_periodic_checks() {
        let mut refresh = Refresh::default();
        assert!(refresh.request(true));
        assert!(!refresh.request(false));
        assert!(refresh.accept_snapshot());
    }
}
