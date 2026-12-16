use super::*;

#[test]
fn normalizes_padded_and_cropped_rows() {
    let data = [99, 0, 0, 0, 0, 3, 2, 1, 255, 0, 0, 0, 0, 0, 0, 6, 5, 4, 255];
    let layout = Layout {
        size: (2, 2),
        offset: 1,
        stride: 10,
        crop: (1, 0, 1, 2),
        bgr: true,
    };
    let frame = layout.unpack(&data).unwrap();
    assert_eq!(frame.size(), (1, 2));
    assert_eq!(frame.pixels(), &[1, 2, 3, 4, 5, 6]);
    let flipped = Layout {
        offset: 11,
        stride: -10,
        bgr: false,
        ..layout
    };
    assert_eq!(flipped.unpack(&data).unwrap().pixels(), &[6, 5, 4, 3, 2, 1]);
    let grid = flipped.grid(&data).unwrap();
    assert_eq!(grid.size, (1, 2));
    assert!(grid.samples[..LumaGrid::LEN / 2].iter().all(|p| *p == 5));
    assert!(grid.samples[LumaGrid::LEN / 2..].iter().all(|p| *p == 2));
}

#[test]
fn rejects_truncated_or_inconsistent_layout() {
    let valid = Layout {
        size: (2, 1),
        offset: 0,
        stride: 8,
        crop: (0, 0, 2, 1),
        bgr: false,
    };
    assert!(valid.unpack(&[1; 7]).is_err());
    for bad in [
        Layout { stride: 4, ..valid },
        Layout {
            crop: (1, 0, 2, 1),
            ..valid
        },
        Layout {
            offset: usize::MAX,
            ..valid
        },
        Layout {
            crop: (0, 0, 0, 1),
            ..valid
        },
    ] {
        assert!(bad.unpack(&[0; 8]).is_err());
        assert!(bad.grid(&[0; 8]).is_err());
    }
}

#[test]
fn synthetic_source_negotiates_and_revokes_without_a_desktop() {
    gst::init().unwrap();
    let source = gst::ElementFactory::make("videotestsrc")
        .property("is-live", true)
        .property_from_str("pattern", "white")
        .build()
        .unwrap();
    let (stream, mut finished) = WindowStream::start(move || Ok((source, None)));
    let deadline = Instant::now() + Duration::from_secs(4);
    let frame = loop {
        if let Ok(sample) = stream.snapshot() {
            break sample.decode().unwrap();
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    assert!(frame.pixels().iter().all(|v| *v >= 250));
    let outstanding = stream.snapshot().unwrap();
    assert!(
        outstanding
            .luma_grid()
            .unwrap()
            .samples
            .iter()
            .all(|v| *v >= 250)
    );
    stream.revoke();
    assert!(outstanding.luma_grid().is_err());
    assert!(stream.snapshot().is_err());
    assert!(matches!(
        outstanding.decode(),
        Err(StreamError::Disconnected)
    ));
    while finished.try_recv().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn live_ticket_tracks_a_changed_source_and_decodes_the_same_observation() {
    gst::init().unwrap();
    let source = gst::ElementFactory::make("videotestsrc")
        .property("is-live", true)
        .property_from_str("pattern", "black")
        .build()
        .unwrap();
    let control = source.clone();
    let (stream, _finished) = WindowStream::start(move || Ok((source, None)));
    let deadline = Instant::now() + Duration::from_secs(5);
    let ticket = loop {
        if let Ok(sample) = stream.snapshot() {
            break sample;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    };
    assert!(ticket.luma_grid().unwrap().samples.iter().all(|v| *v < 5));
    control.set_property_from_str("pattern", "white");
    while ticket.luma_grid().unwrap().samples[0] < 250 {
        assert!(Instant::now() < deadline, "latest sample did not advance");
        thread::sleep(Duration::from_millis(10));
    }
    let (frame, grid, stamp) = ticket.observation().unwrap();
    assert!(stamp.number >= 2);
    assert_eq!(grid.size, frame.size());
    assert!(grid.samples.iter().all(|v| *v >= 250));
    assert!(frame.pixels().iter().all(|v| *v >= 250));
}

#[test]
fn eos_invalidates_the_last_frame() {
    gst::init().unwrap();
    let source = gst::ElementFactory::make("videotestsrc")
        .property("num-buffers", 1i32)
        .build()
        .unwrap();
    let (stream, mut finished) = WindowStream::start(move || Ok((source, None)));
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(end) = finished.try_recv().unwrap() {
            assert!(matches!(end, Err(StreamError::Disconnected)));
            break;
        }
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(10));
    }
    assert!(matches!(stream.snapshot(), Err(StreamError::Disconnected)));
}
