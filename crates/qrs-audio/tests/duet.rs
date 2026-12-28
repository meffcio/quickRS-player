//! The null backend's unplug switch is global, so this needs an isolated test process.
use std::time::{Duration, Instant};

use qrs_audio::backend::{Backend, DeviceId, null::set_unplugged};
use qrs_audio::decode::SongBuffer;
use qrs_audio::{Engine, InputRoute, Route};

fn wait_for<T>(mut poll: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = poll() {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn reconnecting_the_second_cable_preserves_the_main_song_clock() {
    let e = Engine::new();
    let route = |id: &str| InputRoute {
        device: DeviceId {
            backend: Backend::Null,
            id: id.into(),
        },
        channel: 0,
    };
    let main = Route {
        input: Some(route("null")),
        output: Some(route("null").device),
        ..Default::default()
    };
    e.open(main.clone());
    assert!(e.settle(Duration::from_secs(5)));
    e.load_song(SongBuffer {
        rate: 48000,
        samples: std::sync::Arc::new(vec![0; 48000 * 2 * 60]),
    });
    e.play(Some(7.0));
    // The first capture packet is timestamped one input period before its delivery.
    wait_for(|| (e.position() > 7.05).then_some(()));
    let connect = || {
        let pending = e.second_input(route("null:sine"), false, 0.001);
        let mut cable = wait_for(|| pending.poll()).unwrap();
        let onset = wait_for(|| cable.onsets().find_map(|o| o.song_time));
        (cable, onset)
    };
    let (first, at) = connect();
    assert!(at >= 7.0);
    set_unplugged(true);
    wait_for(|| (!first.connected()).then_some(()));
    let before = e.position();
    assert!(e.playing());
    assert_eq!(e.status().route, main);
    wait_for(|| (e.position() > before + 0.1).then_some(()));
    set_unplugged(false);
    let (second, after) = connect();
    assert!(second.connected());
    assert!(after >= before && after > at);
    assert_eq!(e.status().route, main);
    assert!(e.take_onsets().is_empty());
}
