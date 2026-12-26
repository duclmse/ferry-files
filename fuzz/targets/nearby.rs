//! What another computer on the network sends: messages, offers, and files in pieces. The first
//! byte picks which, and is the size a file was offered with.
#![no_main]
use ferry_core::nearby::wire::{
    Answer, Body, Done, Hello, Number, OFFER, Offer, Reveal, SMALL, check_for, computer, read,
    shown,
};
use std::io::Read;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((&which, rest)) = data.split_first() else {
        return;
    };
    match which {
        0 => {
            for windows in [false, true] {
                let Ok(offer) = read::<Offer>(&mut &rest[..], OFFER) else {
                    return;
                };
                let Ok(c) = check_for(offer, windows) else {
                    continue;
                };
                for i in &c.items {
                    let ok = |n: &str| !n.is_empty() && n != "." && n != ".." && !n.contains('\0');
                    assert!(i.path.split('/').all(ok), "{:?}", i.path);
                    assert!(!windows || !i.path.contains(['\\', ':']), "{:?}", i.path);
                }
            }
        }
        1 => {
            if let Ok(Hello::Pair { name, .. }) = read(&mut &rest[..], SMALL) {
                let _ = (computer(&name), shown(&name, 20));
            }
            let _ = read::<Number>(&mut &rest[..], SMALL);
            let _ = read::<Reveal>(&mut &rest[..], SMALL);
            let _ = read::<Answer>(&mut &rest[..], SMALL);
            let _ = read::<Done>(&mut &rest[..], OFFER);
        }
        size => {
            let mut from = rest;
            let mut body = Body::new(&mut from, size as u64);
            let mut got = vec![];
            let _ = (&mut body).take(1 << 20).read_to_end(&mut got);
            assert!(got.len() <= size as usize);
            let _ = body.skip();
        }
    }
});
