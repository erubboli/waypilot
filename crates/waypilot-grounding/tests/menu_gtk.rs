//! The only dispatch target is this test's own synthetic GTK subprocess.
use std::{
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use waypilot_core::demo::synthetic_desktop_context;
use waypilot_grounding::{Cancellation, accessibility::menus};
struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires a private GTK3 Broadway display, D-Bus and AT-SPI registry"]
fn opens_a_real_gtk_menu_without_activating_the_command() {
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
    let route = vec!["File".into(), "Export".into(), "PDF".into()];
    let start = Instant::now();
    let ticket = loop {
        assert!(app.0.try_wait().unwrap().is_none());
        if let Some(review) = menus::review(&win, &mon, &route, &cancel) {
            break review;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "GTK menu not discoverable"
        );
        thread::sleep(Duration::from_millis(120));
    };
    assert_eq!(
        ticket.execute(&cancel, || true),
        menus::Outcome::StoppedBeforeCommand(2)
    );
    thread::sleep(Duration::from_millis(120));
    assert!(app.0.try_wait().unwrap().is_none());
}
