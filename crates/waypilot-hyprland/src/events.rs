//! Coalesced desktop invalidations. Titles and event payloads stay off the UI queue.
use crate::ipc::resolve_hyprland_sockets;
use futures_channel::mpsc::{self, Receiver, Sender};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum DesktopChange {
    Refresh,
    Focus,
    Title(Option<u64>),
    VerifySource,
}

fn address(raw: &str) -> Option<u64> {
    let hex = raw.strip_prefix("0x").unwrap_or(raw);
    if hex.len() > 16 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(hex, 16).ok().filter(|v| *v != 0)
}

impl DesktopChange {
    /// Only a positively identified, unrelated title can use a soft refresh.
    pub fn invalidates_targets(self, active: Option<&str>, selected: Option<&str>) -> bool {
        !matches!((self,active.and_then(address),selected.and_then(address)),
            (Self::Title(Some(id)),Some(a),Some(s)) if id!=a && id!=s)
    }
}

fn classify(line: &str) -> DesktopChange {
    match line.split_once(">>") {
        Some(("windowtitle", raw)) => {
            DesktopChange::Title(address(raw.trim_end_matches(['\r', '\n'])))
        }
        Some(("windowtitlev2", raw)) => {
            DesktopChange::Title(raw.split_once(',').and_then(|(id, _)| address(id)))
        }
        Some(("activewindow" | "activewindowv2" | "focusedmon" | "focusedmonv2", _)) => {
            DesktopChange::Focus
        }
        _ => DesktopChange::Refresh,
    }
}

/// Each sender has one reserved slot. A focus burst cannot swallow the
/// window-close signal, and neither queue carries window titles.
pub fn subscribe() -> Receiver<DesktopChange> {
    let (mut tx, rx) = mpsc::channel(8);
    let mut close = tx.clone();
    thread::spawn(move || {
        let mut reconnect = false;
        while !tx.is_closed() {
            if let Ok((_, path)) = resolve_hyprland_sockets()
                && let Ok(stream) = UnixStream::connect(path)
            {
                if reconnect {
                    let _ = close.try_send(DesktopChange::VerifySource);
                }
                let _ = read_events(stream, &mut tx, &mut close);
                // A lost subscription may have missed the shared window closing.
                let _ = close.try_send(DesktopChange::VerifySource);
            }
            reconnect = true;
            thread::sleep(Duration::from_millis(500));
        }
    });
    rx
}

fn read_events(
    stream: UnixStream,
    tx: &mut Sender<DesktopChange>,
    close: &mut Sender<DesktopChange>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    // A full title queue must never hide a target change. Reserve the
    // original sender for unconditional invalidations, including overflow.
    let mut titles = tx.clone();
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    const LIMIT: usize = 64 * 1024;
    while !tx.is_closed() {
        let mut bounded = reader.by_ref().take((LIMIT - line.len()) as u64);
        match bounded.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) if line.last() == Some(&b'\n') => {
                if line.starts_with(b"closewindow>>") {
                    let _ = close.try_send(DesktopChange::VerifySource);
                } else if invalidates(&String::from_utf8_lossy(&line)) {
                    let event = classify(&String::from_utf8_lossy(&line));
                    if matches!(event, DesktopChange::Title(_)) {
                        if titles.try_send(event).is_err() {
                            let _ = tx.try_send(DesktopChange::Refresh);
                        }
                    } else {
                        let _ = tx.try_send(event);
                    }
                }
                line.clear();
            }
            Ok(_) => break,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn invalidates(line: &str) -> bool {
    let Some((event, _)) = line.split_once(">>") else {
        return false;
    };
    matches!(
        event,
        "activewindow"
            | "activewindowv2"
            | "focusedmon"
            | "focusedmonv2"
            | "workspace"
            | "workspacev2"
            | "moveworkspace"
            | "moveworkspacev2"
            | "openwindow"
            | "closewindow"
            | "movewindow"
            | "movewindowv2"
            | "windowresized"
            | "windowtitle"
            | "windowtitlev2"
            | "fullscreen"
            | "changefloatingmode"
            | "minimize"
            | "monitoradded"
            | "monitoraddedv2"
            | "monitorremoved"
            | "monitorremovedv2"
            | "configreloaded"
            | "activespecial"
            | "activespecialv2"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn detects_desktop_drift_but_not_arbitrary_payloads() {
        for name in [
            "workspacev2",
            "activewindowv2",
            "closewindow",
            "movewindowv2",
            "windowresized",
            "fullscreen",
            "monitoraddedv2",
            "monitorremoved",
            "windowtitlev2",
            "focusedmon",
        ] {
            assert!(invalidates(&format!("{name}>>data")), "{name}");
        }
        assert!(!invalidates("unknown>>workspacev2>>private"));
        assert!(!invalidates("broken"));
    }

    #[test]
    fn title_notifications_are_scoped_without_losing_focus_or_close() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let (mut tx, mut rx) = mpsc::channel(8);
        writer.write_all(b"windowtitle>>abc\nwindowtitlev2>>0xABC,private,title\nactivewindowv2>>abc\nclosewindow>>def\n").unwrap();
        drop(writer);
        let mut close = tx.clone();
        read_events(reader, &mut tx, &mut close).unwrap();
        for _ in 0..2 {
            let event = rx.try_recv().unwrap();
            assert!(!event.invalidates_targets(Some("0xdef"), Some("0x123")));
            for other in [None, Some("0x0"), Some("unknown"), Some("0x00abc")] {
                assert!(event.invalidates_targets(other, Some("0xdef")));
                assert!(event.invalidates_targets(Some("0xdef"), other));
            }
        }
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::Focus);
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::VerifySource);
    }

    #[test]
    fn title_overflow_and_malformed_events_fail_closed() {
        for raw in [
            "windowtitle>>0",
            "windowtitlev2>>abc",
            "windowtitlev2>>+ff,private",
            "windowtitle>>xyz",
        ] {
            assert!(classify(raw).invalidates_targets(Some("0x123"), Some("0x123")));
        }
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let (mut tx, mut rx) = mpsc::channel(0);
        writer
            .write_all(b"windowtitle>>abc\nwindowtitle>>def\nclosewindow>>def\n")
            .unwrap();
        drop(writer);
        let mut close = tx.clone();
        read_events(reader, &mut tx, &mut close).unwrap();
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::Title(Some(0xabc)));
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::Refresh);
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::VerifySource);
    }

    #[test]
    fn focus_bursts_do_not_hide_close_events() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let (mut tx, mut rx) = mpsc::channel(0);
        writer.write_all(b"work").unwrap();
        writer.write_all(b"spacev2>>1,A\nfullscreen>>1\n").unwrap();
        writer
            .write_all(b"closewindow>>abc\nactivewindowv2>>def\nclosewindow>>ghi\n")
            .unwrap();
        drop(writer);
        let mut close = tx.clone();
        read_events(reader, &mut tx, &mut close).unwrap();
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::Refresh);
        assert_eq!(rx.try_recv().unwrap(), DesktopChange::VerifySource);
        assert!(rx.try_recv().is_err());
    }
}
