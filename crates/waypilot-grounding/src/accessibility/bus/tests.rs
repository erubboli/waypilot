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

struct Node {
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
        StateSet::new(State::Visible | State::Showing | State::Enabled | State::Focused)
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
        let node = |role, name: &str, children: &[&str]| Node {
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
                node(Role::Application, "", &["/editor", "/second", "/third"]),
            ),
            (
                "/editor",
                node(Role::Frame, "Editor", &["/button", "/password", "/editor"]),
            ),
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
        for path in ["/button", "/password", "/nested"] {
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
