//! What revision 6 of the window-management protocol changed on metator's
//! side: metator binds the global at its revision and refuses a compositor
//! of an earlier one, every proposal carries a serial and a committed size
//! is told apart by the serial it answers (no guessing on sizes), and tiles
//! go on the output's grid of whole physical pixels from its exact scale.

use victi_config::MetatorConfig;

use super::*;

fn stacking() -> MetatorConfig {
    MetatorConfig {
        mode: victi_config::Mode::Stacking,
        ..MetatorConfig::default()
    }
}

fn proposals(log: &[Req], name: &str) -> Vec<(i32, i32)> {
    log.iter()
        .filter_map(|r| match r {
            Req::Propose(n, w, h) if n == name => Some((*w, *h)),
            _ => None,
        })
        .collect()
}

/// A compositor of a revision before the sixth advertises version 1:
/// metator does not bind it (that would be a registry error saying nothing
/// about revisions) and ends with an error that says what to do.
#[test]
fn a_compositor_of_an_earlier_revision_is_refused_before_binding() {
    let mut h = Harness::with_global_version(1);
    let (client_socket, server_socket) = UnixStream::pair().unwrap();
    h.client = Some(
        h.handle
            .insert_client(server_socket, fake::client_data())
            .expect("cannot insert the client"),
    );
    let wm = thread::spawn(move || {
        let conn = wayland_client::Connection::from_socket(client_socket).expect("cannot use the socket");
        metator::run(conn, Options::new(MetatorConfig::default()))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !wm.is_finished() {
        h.pump();
        assert!(Instant::now() < deadline, "metator did not end");
        thread::sleep(Duration::from_millis(1));
    }
    let error = wm.join().unwrap().expect_err("metator ran on an earlier revision");
    assert!(matches!(error, metator::Error::EarlierRevision(1)), "{error}");
    let message = error.to_string();
    assert!(
        message.contains("earlier revision") && message.contains("revision 6") && message.contains("same release"),
        "{message}"
    );
    assert!(h.fake.manager.is_none(), "metator bound the global");
    assert!(h.fake.errors.is_empty(), "{:?}", h.fake.errors);
}

/// The documented ambiguity (architecture.md, "Settling"): two proposals
/// out, one commit that matches neither. A client that skipped the first
/// and rounded the second answers the newest: followed. One that answered
/// the first (a minimum it does not tell) is a late answer: not followed,
/// until it answers the second with the same size, which limen reports too:
/// then metator's record follows what the window draws (before, it stayed
/// at the proposed size while the window drew another).
#[test]
fn the_same_commit_is_told_apart_by_its_serial() {
    for skipped_the_first in [true, false] {
        let mut h = Harness::new();
        h.connect(stacking(), None);
        h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
        h.add_seat();
        h.add_window("w1");
        h.resize("w1", 800, 600);
        h.update();
        h.update();
        h.window("w1").maximize_requested();
        let log = h.update();
        assert_eq!(proposals(&log, "w1"), [(1920, 1040)], "{log:#?}");
        h.window("w1").unmaximize_requested();
        let log = h.update();
        assert_eq!(proposals(&log, "w1"), [(800, 600)], "{log:#?}");
        if skipped_the_first {
            // Rounded to its cells, an answer to the newest: followed.
            h.resize_as("w1", 792, 595, Ack::Newest);
            let log = h.update();
            assert_eq!(proposals(&log, "w1"), [(792, 595)], "followed: {log:#?}");
            h.resize("w1", 792, 595);
            let log = h.update();
            assert!(proposals(&log, "w1").is_empty(), "settled: {log:#?}");
        } else {
            // It cannot go below 1910 × 1040: the answer to the first.
            h.resize_as("w1", 1910, 1040, Ack::Oldest);
            let log = h.update();
            assert!(proposals(&log, "w1").is_empty(), "a late answer: {log:#?}");
            // Its answer to the second, the same size: limen says it.
            h.resize_as("w1", 1910, 1040, Ack::Newest);
            let log = h.update();
            assert_eq!(proposals(&log, "w1"), [(1910, 1040)], "followed: {log:#?}");
            h.resize("w1", 1910, 1040);
            let log = h.update();
            assert!(proposals(&log, "w1").is_empty(), "settled: {log:#?}");
        }
        assert_eq!(h.finish(), Exit::Finished);
    }
}

/// A size of the window's own (serial 0) is followed even while proposals
/// are out: it acked none of them.
#[test]
fn a_size_of_its_own_is_followed_while_proposals_are_out() {
    let mut h = Harness::new();
    h.connect(stacking(), None);
    h.add_output(30, (0, 0, 1920, 1080), (0, 40, 1920, 1040));
    h.add_seat();
    h.add_window("w1");
    h.resize("w1", 800, 600);
    h.update();
    h.update();
    h.window("w1").maximize_requested();
    h.update();
    h.window("w1").unmaximize_requested();
    h.update();
    h.resize_as("w1", 700, 500, Ack::None);
    let log = h.update();
    assert_eq!(proposals(&log, "w1"), [(700, 500)], "{log:#?}");
    assert_eq!(h.finish(), Exit::Finished);
}

/// On an output at 1.25 (scale 150) placed at x 1920, with a bar of 30
/// (off the grid of 4): every tile's edges, and so the gaps between them,
/// are whole physical pixels, the gaps all alike, the tiles inside the
/// usable area.
#[test]
fn tiles_lie_on_whole_physical_pixels_at_a_fractional_scale() {
    for (scale, step) in [(150, 4), (180, 2), (160, 3)] {
        let mut h = Harness::new();
        h.connect(MetatorConfig::default(), None);
        h.add_output_scaled(30, (1920, 0, 1536, 864), (1920, 30, 1536, 834), scale);
        h.add_seat();
        for name in ["w1", "w2", "w3"] {
            h.add_window(name);
        }
        let log = h.update();
        let mut tiles = Vec::new();
        for name in ["w1", "w2", "w3"] {
            let (x, y) = position(&log, name).expect("placed");
            let (w, hh) = *proposals(&log, name).last().expect("proposed");
            tiles.push((x, y, w, hh));
            for (v, origin) in [(x, 1920), (x + w, 1920), (y, 0), (y + hh, 0)] {
                assert_eq!(
                    (v - origin).rem_euclid(step),
                    0,
                    "scale {scale}: {name} {x},{y} {w}×{hh}"
                );
            }
            assert!(y >= 30 && y + hh <= 864, "scale {scale}: {name} leaves the usable area");
        }
        // Columns side by side, one gap apart, the same gap every time.
        tiles.sort();
        let gaps: Vec<i32> = tiles.windows(2).map(|p| p[1].0 - (p[0].0 + p[0].2)).collect();
        assert!(
            gaps.iter().all(|&g| g > 0 && g % step == 0 && g == gaps[0]),
            "scale {scale}: gaps {gaps:?}"
        );
        assert_eq!(h.finish(), Exit::Finished);
    }
}
