//! The player's sound: 16-bit samples from ffmpeg played through the system's output.

use super::*;

/// Plays 16-bit samples read from `out` until it ends or the player stops it (the sender gone).
pub(super) fn play_sound(
    out: impl Read + Send + 'static,
    ctl: mpsc::Receiver<SoundCtl>,
    volume: f32,
    speed: f32,
) {
    let Ok(mut output) = rodio::DeviceSinkBuilder::open_default_sink() else {
        return;
    };
    // Dropped when the sound ends, which isn't worth a line on stderr.
    output.log_on_drop(false);
    let sink = rodio::Player::connect_new(output.mixer());
    sink.set_volume(volume);
    sink.set_speed(speed);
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
    type Item = rodio::Sample;

    fn next(&mut self) -> Option<rodio::Sample> {
        let mut b = [0u8; 2];
        self.out.read_exact(&mut b).ok()?;
        Some(rodio::Sample::from(i16::from_le_bytes(b)) / 32768.0)
    }
}

impl<R: Read> rodio::Source for Pcm<R> {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        const { rodio::ChannelCount::new(CHANNELS).unwrap() }
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        const { rodio::SampleRate::new(RATE).unwrap() }
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}
