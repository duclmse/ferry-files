//! The player's sound: 16-bit samples from ffmpeg played through the system's output.

use super::*;

/// Plays 16-bit samples read from `out` until it ends or the player stops it (the sender gone).
pub(super) fn play_sound(
    out: impl Read + Send + 'static,
    ctl: mpsc::Receiver<SoundCtl>,
    volume: f32,
    speed: f32,
    paused: bool,
) {
    let Ok((_stream, handle)) = rodio::OutputStream::try_default() else {
        return;
    };
    let Ok(sink) = rodio::Sink::try_new(&handle) else {
        return;
    };
    sink.set_volume(volume);
    sink.set_speed(speed);
    if paused {
        sink.pause();
    }
    sink.append(Pcm {
        out: std::io::BufReader::with_capacity(64 * 1024, out),
    });
    loop {
        match ctl.recv_timeout(Duration::from_millis(200)) {
            Ok(SoundCtl::Pause) => sink.pause(),
            Ok(SoundCtl::Play) => sink.play(),
            Ok(SoundCtl::Volume(v)) => sink.set_volume(v),
            Ok(SoundCtl::Speed(s)) => sink.set_speed(s),
            Err(mpsc::RecvTimeoutError::Timeout) if sink.empty() => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    sink.stop();
}

/// ffmpeg's sound as rodio takes it.
struct Pcm<R: Read> {
    out: std::io::BufReader<R>,
}

impl<R: Read> Iterator for Pcm<R> {
    type Item = i16;

    fn next(&mut self) -> Option<i16> {
        let mut b = [0u8; 2];
        self.out.read_exact(&mut b).ok()?;
        Some(i16::from_le_bytes(b))
    }
}

impl<R: Read> rodio::Source for Pcm<R> {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        CHANNELS
    }

    fn sample_rate(&self) -> u32 {
        RATE
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}
