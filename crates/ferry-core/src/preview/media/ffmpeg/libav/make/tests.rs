use super::*;

#[test]
fn a_size_is_even_and_never_bigger() {
    assert_eq!(sized(1920, 1080, None), (1920, 1080));
    assert_eq!(sized(3840, 2160, Some(1080)), (1920, 1080));
    // On its side, the shorter one still.
    assert_eq!(sized(2160, 3840, Some(720)), (720, 1280));
    assert_eq!(sized(640, 480, Some(1080)), (640, 480));
    assert_eq!(sized(853, 481, None), (854, 482));
    assert_eq!(sized(1, 1, None), (2, 2));
}

#[test]
fn a_small_file_isnt_given_many_more_bits() {
    let good = |have| bits_for(1920, 1080, 25.0, Quality::Good, have);
    assert_eq!(good(0.0), 5_184_000);
    assert_eq!(good(50e6), 5_184_000);
    assert_eq!(good(2e6), 3_000_000);
    assert_eq!(good(1000.0), 200_000);
}
