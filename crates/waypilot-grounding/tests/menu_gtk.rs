//! The only dispatch target is this test's own synthetic GTK subprocess.
use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use waypilot_core::demo::synthetic_desktop_context;
use waypilot_core::snapshot::Proposal;
use waypilot_grounding::{
    Cancellation,
    accessibility::{controls, menus},
};
struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires a private GTK3 Broadway display, D-Bus and AT-SPI registry"]
fn verifies_gtk_controls_and_stops_before_a_menu_command() {
    assert_eq!(std::env::var("GDK_BACKEND").as_deref(), Ok("broadway"));
    let mut app = Fixture(
        Command::new("python3")
            .args([
                "-c",
                r#"
import gi, os
gi.require_version('Gtk', '3.0')
from gi.repository import Gtk
win = Gtk.Window(title='Waypilot fixture ' + str(os.getpid()))
win.set_default_size(600, 400)
bar = Gtk.MenuBar()
root = Gtk.MenuItem(label='File')
drop = Gtk.Menu()
item = Gtk.MenuItem(label='Export')
sub = Gtk.Menu()
leaf = Gtk.MenuItem(label='PDF')
leaf.connect('activate', lambda *_: os._exit(42))
sub.append(leaf)
item.set_submenu(sub)
drop.append(item)
root.set_submenu(drop)
bar.append(root)
box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL)
box.pack_start(bar, False, False, 0)
wrap = Gtk.CheckButton(label='Word wrap')
preview = Gtk.Button(label='Preview')
preview.connect('clicked', lambda button: button.set_sensitive(False))
box.pack_start(wrap, False, False, 0)
box.pack_start(preview, False, False, 0)
zoom = Gtk.Button(label='Zoom in')
clicks = []
def zoom_once(*_):
    if clicks:
        os._exit(43)
    clicks.append(1)
zoom.connect('clicked', zoom_once)
box.pack_start(zoom, False, False, 0)
entry = Gtk.Entry()
entry.get_accessible().set_name('Find')
entry.connect('activate', lambda *_: os._exit(44))
def verify_text(field):
    if field.get_text() != 'café 東京':
        os._exit(45)
entry.connect('changed', verify_text)
box.pack_start(entry, False, False, 0)
secret = Gtk.Entry(visibility=False)
secret.get_accessible().set_name('Filter')
box.pack_start(secret, False, False, 0)
combo = Gtk.ComboBoxText()
combo.get_accessible().set_name('Zoom')
for name in ['100%', '150%']:
    combo.append_text(name)
combo.set_active(0)
box.pack_start(combo, False, False, 0)
ambiguous = Gtk.ComboBoxText()
ambiguous.get_accessible().set_name('Theme')
for name in ['Light', 'Dark', 'dark']:
    ambiguous.append_text(name)
ambiguous.set_active(0)
box.pack_start(ambiguous, False, False, 0)
order = Gtk.ListBox()
order.get_accessible().set_name('Sort by')
order.set_selection_mode(Gtk.SelectionMode.SINGLE)
for name in ['Name', 'Size']:
    row = Gtk.ListBoxRow()
    row.get_accessible().set_name(name)
    row.add(Gtk.Label(label=name))
    order.add(row)
order.select_row(order.get_row_at_index(0))
box.pack_start(order, False, False, 0)
scroll = Gtk.ScrolledWindow()
scroll.set_overlay_scrolling(False)
scroll.add(Gtk.Label(label='line\n' * 200))
box.pack_start(scroll, True, True, 0)
win.add(box)
win.show_all()
Gtk.main()
"#,
            ])
            .spawn()
            .unwrap(),
    );
    let ctx = synthetic_desktop_context();
    let mut win = ctx.active_window.unwrap();
    win.pid = Some(app.0.id() as i32);
    win.title = format!("Waypilot fixture {}", app.0.id());
    let mon = ctx.focused_monitor.unwrap();
    let cancel = Cancellation::default();
    let route = Proposal::Menus(vec!["File".into(), "Export".into(), "PDF".into()]);
    let start = Instant::now();
    let ticket = loop {
        assert!(app.0.try_wait().unwrap().is_none());
        if let Some(review) = controls::review(&win, &mon, "File", &route, &cancel) {
            break review;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "GTK menu not discoverable"
        );
        thread::sleep(Duration::from_millis(120));
    };
    let review =
        |name: &str, intent: Proposal| controls::review(&win, &mon, name, &intent, &cancel);
    assert!(
        review("Filter", Proposal::Fill).is_none(),
        "password entry accepted"
    );
    let field = || review("Find", Proposal::Fill).expect("empty GTK entry not found");
    assert_eq!(
        field().execute(&cancel, || true),
        controls::Outcome::Stopped
    );
    assert_eq!(
        field().insert("a\nb", &cancel, || true),
        controls::Outcome::Stopped
    );
    let old = field();
    assert_eq!(
        field().insert("café 東京", &cancel, || true),
        controls::Outcome::Inserted(7)
    );
    assert!(review("Find", Proposal::Fill).is_none());
    assert_eq!(
        old.insert("replacement", &cancel, || true),
        controls::Outcome::Stopped
    );
    assert!(
        review("Theme", Proposal::Select).is_none(),
        "duplicate choices must block review"
    );
    for (name, current, next) in [("Zoom", "100%", "150%"), ("Sort by", "Name", "Size")] {
        let pick = || review(name, Proposal::Select).unwrap_or_else(|| panic!("missing {name}"));
        let old = pick();
        assert_eq!(old.current_choice(), Some(current));
        assert_eq!(old.options(), vec![next]);
        assert_eq!(
            pick().choose("invalid", &cancel, || true),
            controls::Outcome::Stopped
        );
        assert_eq!(
            pick().choose(next, &cancel, || false),
            controls::Outcome::Stopped
        );
        assert_eq!(
            pick().choose(next, &cancel, || true),
            controls::Outcome::Selected
        );
        assert_eq!(pick().current_choice(), Some(next));
        assert_eq!(
            old.choose(next, &cancel, || true),
            controls::Outcome::Stopped
        );
    }
    let scroll = || review("Vertical scrollbar", Proposal::Scroll).expect("missing scrollbar");
    let old = scroll();
    assert_eq!(old.options(), vec!["Down"]);
    assert_eq!(
        scroll().choose("Down", &cancel, || true),
        controls::Outcome::Scrolled
    );
    assert_eq!(
        old.choose("Down", &cancel, || true),
        controls::Outcome::Stopped
    );
    assert_eq!(
        scroll().choose("Up", &cancel, || true),
        controls::Outcome::Scrolled
    );
    let mut stale = review("Word wrap", Proposal::SetChecked(true));
    for desired in [true, false] {
        let check = review("Word wrap", Proposal::SetChecked(desired)).unwrap();
        assert_eq!(
            check.execute(&cancel, || true),
            controls::Outcome::Checked(desired)
        );
        assert!(review("Word wrap", Proposal::SetChecked(desired)).is_none());
        if desired {
            assert_eq!(
                stale.take().unwrap().execute(&cancel, || true),
                controls::Outcome::Stopped
            );
        }
    }
    let button = review("Preview", Proposal::Press).expect("GTK button not discoverable");
    assert_eq!(
        button.execute(&cancel, || true),
        controls::Outcome::ButtonChanged
    );
    assert!(review("Preview", Proposal::Press).is_none());
    let zoom = review("Zoom in", Proposal::Press).unwrap();
    assert_eq!(
        zoom.execute(&cancel, || true),
        controls::Outcome::Unverified
    );
    assert_eq!(
        ticket.execute(&cancel, || true),
        controls::Outcome::Menu(menus::Outcome::StoppedBeforeCommand(2))
    );
    thread::sleep(Duration::from_millis(120));
    assert!(app.0.try_wait().unwrap().is_none());
}
