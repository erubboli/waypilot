//! Exercise the wire protocol with a private bus, never the user's applications.
use super::*;
use atspi::StateSet;
use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
};
use waypilot_core::demo::synthetic_desktop_context;
use zbus::zvariant::OwnedObjectPath;

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

type Calls = std::sync::Arc<std::sync::atomic::AtomicUsize>;
use std::sync::atomic::Ordering::SeqCst;
struct MenuAction(Calls);
#[zbus::interface(name = "org.a11y.atspi.Action")]
impl MenuAction {
    fn get_actions(&self) -> Vec<(String, String, String)> {
        vec![("click".into(), String::new(), String::new())]
    }
    fn do_action(&self, index: i32) -> bool {
        if index != 0 {
            return false;
        }
        self.0.fetch_add(1, SeqCst);
        true
    }
}

struct Node {
    calls: Calls,
    role: Role,
    name: String,
    children: Vec<(String, OwnedObjectPath)>,
}

#[zbus::interface(name = "org.a11y.atspi.Accessible")]
impl Node {
    fn get_role(&self) -> u32 {
        self.role as u32
    }
    fn get_state(&self) -> StateSet {
        let mut states =
            StateSet::new(State::Visible | State::Showing | State::Enabled | State::Focused);
        states.insert(State::Sensitive);
        if self.role == Role::CheckBox && self.calls.load(SeqCst) % 2 == 1 {
            states.insert(State::Checked);
        }
        if self.name == "Preview" && self.calls.load(SeqCst) > 0 {
            states.remove(State::Enabled);
        }
        let depth = match self.name.as_str() {
            "Export" | "Delete" => 1,
            "PDF" => 2,
            _ => 0,
        };
        if self.calls.load(SeqCst) < depth {
            states.remove(State::Showing);
        }
        if self.role == Role::Menu
            && self.calls.load(SeqCst) >= if self.name == "File" { 1 } else { 2 }
        {
            states.insert(State::Expanded);
        }
        states
    }
    fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
        self.children.clone()
    }
    #[zbus(property)]
    fn name(&self) -> &str {
        &self.name
    }
    #[zbus(property)]
    fn description(&self) -> &str {
        "Open settings"
    }
}

struct Component;
#[zbus::interface(name = "org.a11y.atspi.Component")]
impl Component {
    fn get_extents(&self, coord: u32) -> (i32, i32, i32, i32) {
        if coord == CoordType::Window as u32 {
            (25, 40, 32, 32)
        } else {
            (-1, -1, 0, 0)
        }
    }
}

#[test]
fn private_registry_selects_only_unique_pid_and_title() {
    let mut daemon = Daemon(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut address = String::new();
    BufReader::new(daemon.0.stdout.take().unwrap())
        .read_line(&mut address)
        .unwrap();
    async_io::block_on(async {
        let connect = || zbus::connection::Builder::address(address.trim()).unwrap();
        let service = connect()
            .name("org.a11y.atspi.Registry")
            .unwrap()
            .build()
            .await
            .unwrap();
        let client = connect().build().await.unwrap();
        let peer = service.unique_name().unwrap().to_string();
        let calls = Calls::default();
        let node = |role, name: &str, children: &[&str]| Node {
            calls: calls.clone(),
            role,
            name: name.to_string(),
            children: children
                .iter()
                .map(|path| (peer.clone(), OwnedObjectPath::try_from(*path).unwrap()))
                .collect(),
        };
        let server = service.object_server();
        for (path, object) in [
            (
                "/org/a11y/atspi/accessible/root",
                node(Role::DesktopFrame, "", &["/app"]),
            ),
            (
                "/app",
                node(
                    Role::Application,
                    "",
                    &["/editor", "/second", "/third", "/window"],
                ),
            ),
            (
                "/editor",
                node(Role::Frame, "Editor", &["/button", "/password", "/editor"]),
            ),
            (
                "/window",
                node(
                    Role::Frame,
                    "Document",
                    &[
                        "/bar", "/wrap", "/preview", "/remove", "/search1", "/search2",
                    ],
                ),
            ),
            ("/wrap", node(Role::CheckBox, "Word wrap", &[])),
            ("/preview", node(Role::Button, "Preview", &[])),
            ("/remove", node(Role::Button, "Delete", &[])),
            ("/search1", node(Role::Button, "Search", &[])),
            ("/search2", node(Role::Button, "Search", &[])),
            ("/bar", node(Role::MenuBar, "", &["/file", "/button"])),
            ("/file", node(Role::Menu, "File", &["/export", "/delete"])),
            ("/export", node(Role::Menu, "Export", &["/pdf"])),
            ("/delete", node(Role::MenuItem, "Delete", &[])),
            ("/pdf", node(Role::MenuItem, "PDF", &[])),
            ("/second", node(Role::Frame, "Duplicate", &[])),
            ("/third", node(Role::Frame, "Duplicate", &[])),
            ("/button", node(Role::Button, "Settings", &[])),
            (
                "/password",
                node(Role::PasswordText, "never return", &["/nested"]),
            ),
            ("/nested", node(Role::Button, "private", &[])),
        ] {
            server.at(path, object).await.unwrap();
        }
        for path in ["/wrap", "/preview", "/remove", "/search1", "/search2"] {
            server.at(path, Component).await.unwrap();
            server.at(path, MenuAction(calls.clone())).await.unwrap();
        }
        for path in ["/file", "/export", "/delete", "/pdf", "/button"] {
            server.at(path, MenuAction(calls.clone())).await.unwrap();
        }
        for path in [
            "/button",
            "/password",
            "/nested",
            "/file",
            "/export",
            "/delete",
            "/pdf",
        ] {
            server.at(path, Component).await.unwrap();
        }
        let ctx = synthetic_desktop_context();
        let mut win = ctx.active_window.unwrap();
        let mon = ctx.focused_monitor.unwrap();
        win.pid = Some(std::process::id() as i32);
        win.title = "Editor".into();
        let (status, hits) = scan_bus(&client, &win, &mon, None).await.unwrap();
        assert_eq!(status, Status::Ready);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].text.as_untrusted(), "Settings");
        assert_eq!(
            super::super::unique_control(status, &hits, "Settings"),
            Some(waypilot_core::context::LogicalRect::new(49., 88., 32., 32.))
        );
        assert!(super::super::unique_control(status, &hits, "private").is_none());
        let meta = hits[0].semantic.as_ref().unwrap();
        assert!(meta.enabled && meta.focused);
        assert_eq!(
            meta.description.as_ref().unwrap().as_untrusted(),
            "Open settings"
        );
        win.title = "Document".into();
        use super::controls::{Outcome, review_on};
        use waypilot_core::snapshot::Proposal::{Press, SetChecked};
        for (label, request) in [
            ("Delete", Press),
            ("Search", Press),
            ("Word wrap", Press),
            ("Preview", SetChecked(true)),
            ("Word wrap", SetChecked(false)),
        ] {
            assert!(
                review_on(&client, &win, &mon, label, &request)
                    .await
                    .is_none()
            );
        }
        let checkbox = || review_on(&client, &win, &mon, "Word wrap", &SetChecked(true));
        let stale = checkbox().await.unwrap();
        calls.store(1, SeqCst);
        assert_eq!(stale.run(&|| true).await, Outcome::Stopped);
        assert_eq!(calls.swap(0, SeqCst), 1);
        assert_eq!(
            checkbox().await.unwrap().run(&|| true).await,
            Outcome::Checked(true)
        );
        assert!(checkbox().await.is_none());
        assert_eq!(
            review_on(&client, &win, &mon, "Word wrap", &SetChecked(false))
                .await
                .unwrap()
                .run(&|| true)
                .await,
            Outcome::Checked(false)
        );
        assert_eq!(calls.swap(0, SeqCst), 2);
        let button = || review_on(&client, &win, &mon, "Preview", &Press);
        assert_eq!(
            button().await.unwrap().run(&|| false).await,
            Outcome::Stopped
        );
        assert_eq!(calls.load(SeqCst), 0);
        assert_eq!(
            button().await.unwrap().run(&|| true).await,
            Outcome::ButtonChanged
        );
        assert!(button().await.is_none());
        assert_eq!(calls.swap(0, SeqCst), 1);
        let route = vec!["File".to_owned(), "Export".to_owned(), "PDF".to_owned()];
        let review = || menus::review_on(&client, &win, &mon, &route);
        assert!(
            menus::review_on(&client, &win, &mon, &["Settings".to_owned()])
                .await
                .is_none()
        );
        let cancelled = review().await.unwrap();
        assert_eq!(cancelled.run(&|| false).await, menus::Outcome::Stopped);
        assert_eq!(calls.load(SeqCst), 0);
        let interrupted = review().await.unwrap();
        assert_eq!(
            interrupted.run(&|| calls.load(SeqCst) == 0).await,
            menus::Outcome::Stopped
        );
        assert_eq!(
            calls.swap(0, SeqCst),
            1,
            "no second expansion after loss of focus"
        );
        let delete = menus::review_on(&client, &win, &mon, &["File".into(), "Delete".into()])
            .await
            .unwrap();
        assert_eq!(
            delete.run(&|| true).await,
            menus::Outcome::StoppedBeforeCommand(1)
        );
        assert_eq!(calls.swap(0, SeqCst), 1, "never activate the Delete item");
        assert!(menus::review_on(&client, &win, &mon, &[]).await.is_none());
        let approved = review().await.unwrap();
        assert_eq!(
            approved.run(&|| true).await,
            menus::Outcome::StoppedBeforeCommand(2)
        );
        assert_eq!(calls.load(SeqCst), 2);
        win.title = "Duplicate".into();
        assert_eq!(
            scan_bus(&client, &win, &mon, None).await.unwrap().0,
            Status::Unmatched
        );
        win.title = "Editor".into();
        win.pid = Some(std::process::id() as i32 + 1);
        assert_eq!(
            scan_bus(&client, &win, &mon, None).await.unwrap().0,
            Status::Unmatched
        );
    });
}
