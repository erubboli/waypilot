//! Keep task intent separate from provider, capture and execution permissions.
use super::*;
use waypilot_runtime::Mode;

pub(super) struct Layout {
    pub more: gtk4::ToggleButton,
    pub tools: gtk4::Box,
    pub source: gtk4::Box,
    guide: gtk4::ToggleButton,
    act: gtk4::ToggleButton,
    hint: gtk4::Label,
    provider: gtk4::Button,
}
impl Layout {
    pub fn new(target: &gtk4::Button) -> Self {
        let more = gtk4::ToggleButton::with_label("More");
        more.add_css_class("wp-ghost-btn");
        more.set_tooltip_text(Some(
            "Local tools, screenshots, shortcuts and follow-up options",
        ));
        let tools = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        tools.set_visible(false);
        let source = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let guide = gtk4::ToggleButton::with_label("Guide me");
        let act = gtk4::ToggleButton::with_label("Do it for me");
        act.set_group(Some(&guide));
        guide.set_active(true);
        for button in [&guide, &act] {
            button.add_css_class("wp-choice");
            source.append(button);
        }
        let hint = gtk4::Label::builder()
            .wrap(true)
            .xalign(0.)
            .hexpand(true)
            .build();
        hint.add_css_class("wp-drawer-detail");
        source.append(target);
        source.append(&hint);
        let provider = gtk4::Button::with_label("Use ChatGPT");
        provider.add_css_class("wp-ghost-btn");
        source.append(&provider);
        Self {
            more,
            tools,
            source,
            guide,
            act,
            hint,
            provider,
        }
    }
}

impl UiState {
    fn model_ui(&self) -> bool {
        (self.codex || self.ollama_model.is_some())
            && !self.force_demo
            && !self.pointer_enabled()
            && self.session.state().loaded_screenshot_path.is_none()
    }
    pub(super) fn return_to_guidance(&self) {
        self.layout.guide.set_active(true);
    }
    pub(super) fn actions_requested(&self) -> bool {
        self.model_ui() && self.layout.act.is_active() && self.session.mode() == Mode::Manual
    }
    pub(super) fn render_layout(&self) {
        let ui = &self.layout;
        let model = self.model_ui();
        let busy = self.targets.busy();
        let paused = self.session.state().phase == SessionPhase::Paused;
        let pending = self.session.state().phase == SessionPhase::Thinking;
        let more = ui.more.is_active();
        ui.tools.set_visible(more);
        if !more {
            self.shortcuts_box.set_visible(false);
        }
        let show_target = !model && !self.share.running();
        self.target_btn.set_visible(show_target);
        let can_choose = !self.force_demo
            && !self.pointer_enabled()
            && !self.share.running()
            && self.ollama_model.is_none()
            && self.session.state().loaded_screenshot_path.is_none();
        ui.provider.set_visible(can_choose && (!self.codex || more));
        ui.provider.set_sensitive(self.can_switch());
        ui.provider.set_label(if self.codex {
            "Use local search"
        } else {
            "Use ChatGPT"
        });
        for button in [&ui.guide, &ui.act] {
            button.set_visible(model);
            button.set_sensitive(
                !pending
                    && !paused
                    && !busy
                    && !self.session.watching()
                    && self.session.mode() == Mode::Manual,
            );
        }
        ui.source.set_visible(model || show_target);
        ui.hint.set_text(if model {
            match (self.codex, self.actions_requested()) {
                (true, true) => "ChatGPT · actions need approval",
                (false, true) => "Ollama · actions need approval",
                (true, false) => "ChatGPT · instructions only",
                (false, false) => "Ollama · instructions only",
            }
        } else if self.pointer_enabled() {
            ""
        } else {
            "Local search"
        });
        // One primary action at a time. Sharing and emergency stop stay accessible.
        self.share_btn.set_visible(
            self.share.running() || (!model && !self.pointer_enabled() && !self.force_demo),
        );
        self.locate_btn.set_visible(
            !pending
                && !busy
                && (!self.run_available() || more)
                && !matches!(self.share, Share::Selecting(_) | Share::Closing),
        );
        self.entry
            .set_editable(!busy && !pending && !self.session.watching());
        self.pause_btn.set_visible(
            paused || (more && !busy && self.session.state().phase == SessionPhase::Guiding),
        );
        if busy {
            self.step_nav_box.set_visible(false);
        }
    }
    pub(super) fn connect_layout(state: &Rc<RefCell<Self>>) {
        let s = state.borrow();
        for (button, control) in [
            (&s.layout.more, Hud::More),
            (&s.layout.guide, Hud::Guide),
            (&s.layout.act, Hud::DoIt),
        ] {
            trace_button(button, control);
            let weak = Rc::downgrade(state);
            button.connect_clicked(move |_| {
                if let Some(st) = weak.upgrade() {
                    let mut s = st.borrow_mut();
                    if !matches!(control, Hud::More) {
                        s.layout.more.set_active(false);
                    }
                    s.sync_widgets();
                }
            });
        }
        trace_button(&s.layout.provider, Hud::Provider);
        let weak = Rc::downgrade(state);
        s.layout.provider.connect_clicked(move |_| {
            if let Some(st) = weak.upgrade() {
                let mut s = st.borrow_mut();
                if !s.share.running()
                    && !s.pointer_enabled()
                    && s.ollama_model.is_none()
                    && s.can_switch()
                {
                    s.codex = !s.codex;
                    s.layout.more.set_active(false);
                    s.layout.guide.set_active(true);
                    s.session.clear_annotations();
                    s.status_notice = None;
                    s.sync_widgets();
                }
            }
        });
    }
}

#[cfg(test)]
#[test]
#[ignore = "isolated GTK display"]
fn goals_and_tools_are_separate_and_do_not_grant_permission() {
    gtk4::init().unwrap();
    let app = gtk4::Application::builder()
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(gio::Cancellable::NONE).unwrap();
    let state = build_ui(
        &app,
        GuiLaunchOptions {
            force_demo: true,
            ..Default::default()
        },
    );
    let (more, act, guide) = {
        let mut s = state.borrow_mut();
        s.force_demo = false;
        s.codex = true;
        s.sync_widgets();
        assert!(!s.layout.tools.is_visible());
        assert!(s.layout.guide.is_active());
        assert!(!s.layout.act.is_active());
        assert!(!s.share_btn.is_visible());
        assert!(s.locate_btn.label().unwrap().contains("Share"));
        s.entry.set_text("Make the text larger");
        (
            s.layout.more.clone(),
            s.layout.act.clone(),
            s.layout.guide.clone(),
        )
    };
    let settle = || {
        let main = glib::MainLoop::new(None, false);
        let done = main.clone();
        glib::timeout_add_local_once(Duration::from_millis(240), move || done.quit());
        main.run();
    };
    settle();
    assert!(act.is_mapped() && guide.is_mapped());
    let width = state.borrow().entry.width();
    assert!(width > 240, "entry too small: {width}");
    more.emit_clicked();
    assert!(state.borrow().layout.tools.is_visible());
    act.emit_clicked();
    settle();
    {
        let s = state.borrow();
        assert!(s.actions_requested());
        assert!(!s.layout.tools.is_visible());
        assert_eq!(s.entry.text(), "Make the text larger");
        assert_eq!(
            s.session.state().mode,
            waypilot_core::session::OperatingMode::GuidanceOnly
        );
        assert!(!s.share.running());
        assert!(!s.session.pointer_pending());
        assert!(s.layout.hint.text().contains("approval"));
        assert!(!s.layout.provider.is_visible());
    }
    guide.emit_clicked();
    assert!(!state.borrow().actions_requested());
    more.emit_clicked();
    let provider = state.borrow().layout.provider.clone();
    provider.emit_clicked();
    assert!(!state.borrow().codex);
    assert!(!act.is_visible());
    assert!(state.borrow().target_btn.is_visible());
    provider.emit_clicked();
    assert!(guide.is_active() && guide.is_visible());
    assert_eq!(state.borrow().entry.text(), "Make the text larger");
}
