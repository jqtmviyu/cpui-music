use cpui_music::session::{Advance, PlaySession, Repeat};
use rand::rngs::StdRng;

fn rng(seed: u64) -> StdRng {
    use rand::SeedableRng;
    StdRng::seed_from_u64(seed)
}

fn ids(n: usize) -> Vec<i64> {
    (0..n as i64).map(|i| 100 + i).collect()
}

#[test]
fn start_in_order_mode_follows_queue() {
    let mut r = rng(1);
    let s = PlaySession::new(ids(3), 1, false, Repeat::Off, &mut r).unwrap();
    assert_eq!(s.current(), Some(101));
    assert_eq!(s.play_order, vec![0, 1, 2]);
    assert_eq!(s.cursor, 1);
    assert_eq!(s.next_track(), Some(102));
}

#[test]
fn empty_queue_starts_nothing() {
    let mut r = rng(1);
    assert!(PlaySession::new(vec![], 0, false, Repeat::Off, &mut r).is_none());
}

#[test]
fn natural_end_advances_and_preloads_next() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(3), 0, false, Repeat::Off, &mut r).unwrap();
    assert_eq!(
        s.on_natural_end(&mut r),
        Advance::Play { current: 101, next: Some(102) }
    );
    assert_eq!(s.current(), Some(101));
    assert_eq!(s.next_track(), Some(102));
}

#[test]
fn off_repeat_stops_at_end() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(2), 0, false, Repeat::Off, &mut r).unwrap();
    assert!(matches!(s.on_natural_end(&mut r), Advance::Play { .. }));
    assert_eq!(s.on_natural_end(&mut r), Advance::Stop);
    assert_eq!(s.current(), Some(101));
}

#[test]
fn all_repeat_wraps_to_start() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(2), 1, false, Repeat::All, &mut r).unwrap();
    assert_eq!(s.on_natural_end(&mut r), Advance::Play { current: 100, next: Some(101) });
}

#[test]
fn one_repeat_restarts_current_only_on_natural_end() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(3), 1, false, Repeat::One, &mut r).unwrap();
    assert_eq!(
        s.on_natural_end(&mut r),
        Advance::Restart { current: 101 }
    );
    assert_eq!(s.current(), Some(101));
    // 手动下一首仍按列表前进
    assert_eq!(
        s.manual_next(&mut r),
        Advance::Play { current: 102, next: None }
    );
}

#[test]
fn shuffle_keeps_current_and_avoids_immediate_repeat() {
    for seed in 0..50 {
        let mut r = rng(seed);
        let s = PlaySession::new(ids(6), 3, true, Repeat::Off, &mut r).unwrap();
        assert_eq!(s.play_order.len(), 6);
        assert_eq!(s.current(), Some(103), "shuffle must keep current track first");
        let mut sorted = s.play_order.clone();
        sorted.sort();
        assert_eq!(sorted, vec![0, 1, 2, 3, 4, 5]);
        assert_ne!(s.play_order[0], s.play_order[1]);
    }
}

#[test]
fn toggling_shuffle_off_restores_queue_order() {
    let mut r = rng(7);
    let mut s = PlaySession::new(ids(5), 2, true, Repeat::Off, &mut r).unwrap();
    s.toggle_shuffle(&mut r);
    assert_eq!(s.play_order, vec![0, 1, 2, 3, 4]);
    assert_eq!(s.cursor, 2);
    assert_eq!(s.current(), Some(102));
    // 再开随机：当前曲目仍在游标处
    s.toggle_shuffle(&mut r);
    assert_eq!(s.current(), Some(102));
    assert_eq!(s.play_order[s.cursor], 2);
}

#[test]
fn manual_prev_and_next_move_along_play_order() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(3), 1, false, Repeat::Off, &mut r).unwrap();
    assert_eq!(s.manual_prev(), Advance::Play { current: 100, next: Some(101) });
    assert_eq!(s.manual_next(&mut r), Advance::Play { current: 101, next: Some(102) });
}

#[test]
fn failed_tracks_are_skipped_until_queue_exhausted() {
    let mut r = rng(1);
    let mut s = PlaySession::new(ids(3), 0, false, Repeat::Off, &mut r).unwrap();
    // 当前曲目失败 → 跳到 101，再失败 → 102
    assert_eq!(s.advance_after_failure(&mut r), Advance::Play { current: 101, next: Some(102) });
    assert_eq!(s.advance_after_failure(&mut r), Advance::Play { current: 102, next: None });
    assert_eq!(s.advance_after_failure(&mut r), Advance::Stop);
}
