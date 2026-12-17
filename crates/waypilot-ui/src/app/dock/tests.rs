use super::*;

#[test]
#[ignore = "requires an isolated GTK display"]
fn compact_strip_releases_space_without_losing_the_prompt_or_sharing_indicator() {
    gtk4::init().unwrap();
    let window = gtk4::ApplicationWindow::builder()
        .resizable(false)
        .default_width(580)
        .build();
    let shell = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let brand = gtk4::Label::new(Some("WAYPILOT"));
    top.append(&brand);
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    body.set_size_request(620, 290);
    let entry = gtk4::Entry::new();
    entry.set_text("How can I save a copy?");
    body.append(&entry);
    let mut dock = Controls::new(&window, false, &top, &brand, vec![body.clone().upcast()]);
    let stop = gtk4::Button::with_label("ESC");
    top.append(&stop);
    shell.append(&top);
    shell.append(&body);
    window.set_child(Some(&shell));
    let settle = || {
        let main = glib::MainLoop::new(None, false);
        let done = main.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || done.quit());
        main.run();
        (window.width(), window.height())
    };
    window.present();
    let full = settle();
    dock.change(false, true);
    let small = settle();
    assert!(
        small.0 > 0 && small.1 > 0 && small.0 < full.0 && small.1 < full.1,
        "{small:?} vs {full:?}"
    );
    assert!(stop.is_mapped() && !entry.is_mapped());
    assert_eq!(brand.text(), "SHARING");
    dock.task(true, true, false, false);
    assert!(dock.watch.is_visible());
    dock.task(true, true, true, false);
    assert_eq!(dock.watch.label().unwrap(), "Stop watch");
    dock.task(false, false, false, true);
    assert!(!dock.watch.is_visible());
    assert_eq!(dock.tuck.label().unwrap(), "Review frame");
    dock.change(false, true);
    assert_eq!(settle(), full);
    assert!(entry.is_mapped());
    assert_eq!(entry.text(), "How can I save a copy?");
    window.close();
}

#[test]
fn tuck_clears_the_top_controls_and_restores_the_original_position() {
    let mut dock = Dock::default();
    for _ in 0..4 {
        let previous = dock;
        dock.toggle();
        assert!(dock.tucked());
        assert_eq!(dock.position().align, Align::Right);
        assert_ne!(previous.position().bottom, dock.position().bottom);
        dock.move_hud();
        dock.toggle();
        assert_eq!(dock, previous);
        dock.move_hud();
    }
    assert_eq!(dock, Dock::default());
}

#[test]
fn verified_controls_move_the_pill_only_when_covered() {
    let screen = LogicalRect::new(-1920., 0., 1920., 1080.);
    let mut dock = Dock::default();
    let top = LogicalRect::new(900., 80., 60., 30.);
    assert!(!dock.avoid(screen, (680., 300.), LogicalRect::new(20., 60., 40., 24.)));
    assert!(dock.avoid(screen, (680., 300.), top));
    assert!(dock.position().bottom);
    assert!(!dock.avoid(screen, (680., 300.), top));
    dock.toggle();
    let original = dock.expanded;
    assert!(dock.avoid(screen, (300., 55.), LogicalRect::new(1730., 65., 32., 20.)));
    assert!(dock.position().bottom);
    assert_eq!(dock.expanded, original);
    assert!(!dock.avoid(screen, (300., 55.), LogicalRect::new(0., 0., 1920., 1080.)));
}

#[test]
fn hud_can_clear_either_half_of_a_tiled_screen() {
    let screen = LogicalRect::new(0., 0., 2048., 1152.);
    let mut dock = Dock::default();
    for x in [1031., 32.] {
        let app = LogicalRect::new(x, 38., 984., 1102.);
        assert!(dock.avoid(screen, (620., 540.), app));
        let hud = dock.position().bounds(screen, 620., 540.);
        assert!(hud.x + hud.width < app.x || hud.x > app.x + app.width);
        assert!(!dock.avoid(screen, (620., 540.), app));
    }
}

#[test]
fn exclusion_tracks_the_visible_size_and_the_anchor() {
    let mut dock = Dock::default();
    let screen = LogicalRect::new(-1920., 0., 1920., 1080.);
    assert_eq!(
        dock.position().bounds(screen, 740., 400.),
        LogicalRect::new(590., 36., 740., 400.)
    );
    dock.toggle();
    assert_eq!(
        dock.position().bounds(screen, 290., 48.),
        LogicalRect::new(1614., 1016., 290., 48.)
    );
    dock.move_hud();
    assert_eq!(
        dock.position().bounds(screen, 290., 48.),
        LogicalRect::new(1614., 36., 290., 48.)
    );
}
