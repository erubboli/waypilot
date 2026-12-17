//! Short-lived wlr-virtual-pointer-v1 client. Discovery never binds the manager.
use super::{Duration, Error, Gesture, Point, UnixStream};
use rustix::time::{ClockId, clock_gettime};
use std::{net::Shutdown, sync::mpsc};
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_pointer::{Axis, AxisSource, ButtonState},
        wl_registry,
    },
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1 as Manager,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1 as Pointer,
};

struct Client;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
delegate_noop!(Client: ignore Manager);
delegate_noop!(Client: ignore Pointer);

// Bound even a registry roundtrip against an unresponsive compositor. Dropping
// the sender ends the watchdog without shutting down a successful connection.
fn connect(socket: UnixStream, timeout: Duration) -> Result<(Connection, mpsc::Sender<()>), Error> {
    let watchdog = socket.try_clone().map_err(|_| Error::Unavailable)?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if matches!(
            rx.recv_timeout(timeout),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            let _ = watchdog.shutdown(Shutdown::Both);
        }
    });
    Ok((
        Connection::from_socket(socket).map_err(|_| Error::Unavailable)?,
        tx,
    ))
}

pub(super) fn available(socket: UnixStream) -> bool {
    let Ok((connection, _deadline)) = connect(socket, Duration::from_millis(750)) else {
        return false;
    };
    let Ok((globals, _)) = registry_queue_init::<Client>(&connection) else {
        return false;
    };
    globals.contents().with_list(|all| {
        all.iter()
            .any(|g| g.interface == Manager::interface().name && g.version >= 1)
    })
}

fn timestamp() -> u32 {
    let now = clock_gettime(ClockId::Monotonic);
    (now.tv_sec * 1000 + now.tv_nsec / 1_000_000) as u32
}

pub(super) fn perform(
    socket: UnixStream,
    point: Point,
    gesture: Gesture,
    mut check: impl FnMut(bool) -> Result<(), Error>,
) -> Result<(), Error> {
    let (connection, _deadline) = connect(socket, Duration::from_secs(6))?;
    let (globals, queue) =
        registry_queue_init::<Client>(&connection).map_err(|_| Error::Unavailable)?;
    let handle = queue.handle();
    let manager: Manager = globals
        .bind(&handle, 1..=2, ())
        .map_err(|_| Error::Unavailable)?;
    let pointer = manager.create_virtual_pointer(None, &handle, ());
    connection.roundtrip().map_err(|_| Error::Unavailable)?;
    check(false)?;
    pointer.motion_absolute(timestamp(), point.x, point.y, point.w, point.h);
    pointer.frame();
    connection.roundtrip().map_err(|_| Error::Unavailable)?;
    use waypilot_core::diagnostics::{Code, Event, emit};
    emit(Event::Pointer {
        state: Code::MotionConfirmed,
    });
    check(true)?;
    let time = timestamp();
    match gesture {
        Gesture::Click => {
            // A single batch, with no cancellation point between press and release.
            const BTN_LEFT: u32 = 0x110;
            pointer.button(time, BTN_LEFT, ButtonState::Pressed);
            pointer.frame();
            pointer.button(time, BTN_LEFT, ButtonState::Released);
        }
        Gesture::Up | Gesture::Down => {
            let steps = if gesture == Gesture::Up { -1 } else { 1 };
            pointer.axis_source(AxisSource::Wheel);
            pointer.axis_discrete(time, Axis::VerticalScroll, 15. * f64::from(steps), steps);
        }
    }
    pointer.frame();
    emit(Event::Pointer {
        state: Code::GestureQueued,
    });
    // Let the compositor process the entire gesture before removing the
    // virtual device. This is not confirmation of the application's response.
    connection.roundtrip().map_err(|_| Error::Unconfirmed)?;
    emit(Event::Pointer {
        state: Code::CompositorConfirmed,
    });
    pointer.destroy();
    manager.destroy();
    connection.roundtrip().map_err(|_| Error::Unconfirmed)?;
    Ok(())
}
