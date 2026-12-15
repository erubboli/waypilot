//! Coalesced desktop invalidations. Titles and event payloads stay off the UI queue.
use crate::ipc::resolve_hyprland_sockets;
use futures_channel::mpsc::{self, Receiver, Sender};
use std::io::{self, BufRead, BufReader, Read};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Duration;

/// A single sender has one reserved slot; bursts require only one fresh snapshot.
/// Dropping the receiver stops the thread, including during idle reads.
pub fn subscribe() -> Receiver<()> {
    let (mut tx, rx) = mpsc::channel(0);
    thread::spawn(move || {
        let mut reconnect = false;
        while !tx.is_closed() {
            if let Ok((_, path)) = resolve_hyprland_sockets()
                && let Ok(stream) = UnixStream::connect(path)
            {
                if reconnect {
                    let _ = tx.try_send(());
                }
                let _ = read_events(stream, &mut tx);
                let _ = tx.try_send(());
            }
            reconnect = true;
            thread::sleep(Duration::from_millis(500));
        }
    });
    rx
}

fn read_events(stream: UnixStream, tx: &mut Sender<()>) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    const LIMIT: usize = 64 * 1024;
    while !tx.is_closed() {
        let mut bounded = reader.by_ref().take((LIMIT - line.len()) as u64);
        match bounded.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) if line.last() == Some(&b'\n') => {
                if invalidates(&String::from_utf8_lossy(&line)) {
                    let _ = tx.try_send(());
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
    fn fragmented_and_batched_events_produce_one_pending_notification() {
        let (reader, mut writer) = UnixStream::pair().unwrap();
        let (mut tx, mut rx) = mpsc::channel(0);
        writer.write_all(b"work").unwrap();
        writer.write_all(b"spacev2>>1,A\nfullscreen>>1\n").unwrap();
        drop(writer);
        read_events(reader, &mut tx).unwrap();
        rx.try_recv().unwrap();
        assert!(rx.try_recv().is_err());
    }
}
