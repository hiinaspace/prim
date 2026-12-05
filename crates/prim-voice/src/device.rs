//! Audio devices through cpal (the PulseAudio protocol when a server socket exists, which PipeWire
//! desktops provide too, else ALSA; see `audio::dev::host`). The
//! callbacks only copy between the preallocated rings and touch atomics: no allocation,
//! no contended lock, no logging, no IPC.

#[cfg(feature = "device")]
use std::sync::atomic::Ordering;
use std::sync::Arc;

use anyhow::Result;

use crate::shared::Shared;

/// Holds the open streams (dropping it closes them).
pub struct Streams {
    #[cfg(feature = "device")]
    _input: Option<cpal::Stream>,
    #[cfg(feature = "device")]
    _output: Option<cpal::Stream>,
}

#[cfg(not(feature = "device"))]
pub fn open_input(_sh: &Arc<Shared>) -> Result<Streams> {
    Ok(Streams {})
}

#[cfg(not(feature = "device"))]
pub fn open_output(_sh: &Arc<Shared>) -> Result<Streams> {
    Ok(Streams {})
}

/// The microphone stream alone: it is opened when the microphone goes live and closed when it
/// is muted, so a muted person has no capture stream and no microphone indicator.
#[cfg(feature = "device")]
pub fn open_input(sh: &Arc<Shared>) -> Result<Streams> {
    Ok(Streams {
        _input: Some(build_input(sh)?),
        _output: None,
    })
}

#[cfg(feature = "device")]
pub fn open_output(sh: &Arc<Shared>) -> Result<Streams> {
    Ok(Streams {
        _input: None,
        _output: Some(build_output(sh)?),
    })
}

/// A stream error that means "rebuild on the current default device".
#[cfg(feature = "device")]
fn error_callback(sh: &Arc<Shared>) -> impl FnMut(cpal::Error) + Send + 'static {
    let sh = sh.clone();
    move |e: cpal::Error| {
        use cpal::ErrorKind::*;
        if matches!(e.kind(), DeviceNotAvailable | StreamInvalidated) {
            *sh.gen.last_error.lock().unwrap() = format!("{e}");
            sh.gen.reopen.store(true, Ordering::SeqCst);
        }
    }
}

/// Test hook: `PRIM_VOICE_TEST_FAIL_OPEN=<device id>` makes opening that device fail, so the
/// rollback of a failed switch can be tested without a device that really fails.
#[cfg(feature = "device")]
fn test_fail_open(want: &Option<crate::audio::DeviceRef>) -> Result<()> {
    if let (Ok(bad), Some(w)) = (std::env::var("PRIM_VOICE_TEST_FAIL_OPEN"), want) {
        if bad.split(',').any(|b| !b.is_empty() && w.id == b) {
            anyhow::bail!("the device did not open (test fault)");
        }
    }
    Ok(())
}

/// Record which device was opened, and say so when a saved choice is not connected.
#[cfg(feature = "device")]
fn note_pick(sh: &Shared, dir: usize, what: &str, dev: &cpal::Device, missing: Option<String>) {
    use cpal::traits::DeviceTrait;
    let name = dev.description().map(|d| d.name().to_string()).unwrap_or_default();
    sh.gen.switch.set_active(dir, &name);
    match missing {
        Some(n) => {
            eprintln!("prim voice: saved {what} {n:?} is not connected; using the system default");
            sh.gen.switch.set_notice(format!("{n} is not connected; using the system default {what}"));
        }
        None => {
            // A notice about a missing device ends when it is back (or another is chosen).
            if sh.gen.switch.notice().ends_with(&format!("system default {what}")) {
                sh.gen.switch.clear_notice();
            }
        }
    }
}

#[cfg(feature = "device")]
fn build_output(sh: &Arc<Shared>) -> Result<cpal::Stream> {
    use anyhow::Context;
    use cpal::traits::{DeviceTrait, StreamTrait};

    let want = sh.cfg.audio.as_ref().and_then(|a| a.output());
    test_fail_open(&want)?;
    let (dev, missing) = crate::audio::dev::pick(false, &want)?;
    note_pick(sh, crate::devstate::OUT, "speakers", &dev, missing);
    let cfg = cpal::StreamConfig {
        channels: 2,
        sample_rate: crate::shared::SAMPLE_RATE,
        buffer_size: crate::audio::dev::buffer_size(&dev, crate::shared::SAMPLE_RATE, true),
    };
    let ring = sh.out_ring.clone();
    let cb = sh.clone();
    let mut last_us = 0u64;
    let mut burst = 0usize;
    let mut window = crate::shared::BurstWindow::default();
    // A reopened device is a different device: forget what the old one asked for.
    sh.out_burst.store(0, Ordering::Relaxed);
    let stream = dev
        .build_output_stream(
            cfg,
            move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let now = crate::clock::mono_us();
                cb.gen.out_cb_us.store(now, Ordering::Relaxed);
                if last_us != 0 {
                    cb.stats.callback_gap_us.record(now - last_us);
                }
                // Callbacks less than 2 ms apart are one pull split in two (a 1024 quantum through
                // ALSA arrives as 2 x 512): the mixer must keep the sum rendered ahead.
                burst = if now - last_us < 2_000 && last_us != 0 { burst + data.len() / 2 } else { data.len() / 2 };
                cb.out_burst.store(window.record(now, burst), Ordering::Relaxed);
                last_us = now;
                let got = ring.pop(data);
                if got < data.len() {
                    data[got..].fill(0.0);
                    if cb.primed.load(Ordering::Relaxed) {
                        cb.stats.underruns.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if let Some(a) = &cb.cfg.audio {
                    a.condition_output(data);
                }
                for s in data.iter_mut() {
                    *s = s.clamp(-1.0, 1.0);
                }
            },
            error_callback(sh),
            None,
        )
        .context("opening the output stream (48 kHz stereo f32)")?;
    stream.play().context("starting the output stream")?;
    Ok(stream)
}

#[cfg(feature = "device")]
fn build_input(sh: &Arc<Shared>) -> Result<cpal::Stream> {
    use anyhow::Context;
    use cpal::traits::{DeviceTrait, StreamTrait};
    use cpal::SampleFormat;

    let want = sh.cfg.audio.as_ref().and_then(|a| a.input());
    test_fail_open(&want)?;
    let (dev, missing) = crate::audio::dev::pick(true, &want)?;
    note_pick(sh, crate::devstate::IN, "microphone", &dev, missing);
    let sc = dev.default_input_config().context("input config")?;
    let (fmt, channels, rate) = (sc.sample_format(), sc.channels() as usize, sc.sample_rate());
    let mut cfg: cpal::StreamConfig = sc.into();
    cfg.buffer_size = crate::audio::dev::buffer_size(&dev, rate, false);
    // The encoder reads the rate before the first sample can exist.
    sh.gen.capture_rate.store(rate, Ordering::SeqCst);
    let stream = match client_format(fmt) {
        SampleFormat::F32 => input_stream::<f32>(&dev, cfg, channels, sh),
        SampleFormat::I16 => input_stream::<i16>(&dev, cfg, channels, sh),
        SampleFormat::I32 => input_stream::<i32>(&dev, cfg, channels, sh),
        SampleFormat::U16 => input_stream::<u16>(&dev, cfg, channels, sh),
        other => anyhow::bail!("input sample format {other} is not supported"),
    }
    .context("opening the input stream")?;
    stream.play().context("starting the input stream")?;
    Ok(stream)
}

/// The sample format to ask the host for, given the device's native one. The formats the
/// callback reads directly stay; anything else (packed 24-bit, 8-bit) is asked for as
/// `f32`, which the PulseAudio server converts to. Rejecting them would take down a working
/// speaker stream when the person unmutes a 24-bit USB microphone.
#[cfg(feature = "device")]
pub(crate) fn client_format(native: cpal::SampleFormat) -> cpal::SampleFormat {
    use cpal::SampleFormat::*;
    match native {
        F32 | I16 | I32 | U16 => native,
        _ => F32,
    }
}

#[cfg(feature = "device")]
fn input_stream<T>(
    dev: &cpal::Device,
    cfg: cpal::StreamConfig,
    channels: usize,
    sh: &Arc<Shared>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: cpal::SizedSample,
    f32: cpal::FromSample<T>,
{
    use cpal::traits::DeviceTrait;
    let ring = sh.cap_ring.clone();
    let cb = sh.clone();
    dev.build_input_stream(
        cfg,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            cb.gen
                .in_cb_us
                .store(crate::clock::mono_us(), Ordering::Relaxed);
            // Downmix to mono through a stack buffer, in chunks.
            let mut mono = [0f32; 1024];
            for chunk in data.chunks(channels * mono.len()) {
                let frames = chunk.len() / channels;
                for (i, f) in chunk.chunks(channels).take(frames).enumerate() {
                    let mut acc = 0.0f32;
                    for s in f {
                        acc += s.to_sample::<f32>();
                    }
                    mono[i] = acc / channels as f32;
                }
                if let Some(a) = &cb.cfg.audio {
                    a.condition_input(&mut mono[..frames]);
                }
                // A full ring drops samples, as an overrun would.
                ring.push(&mono[..frames]);
            }
        },
        error_callback(sh),
        None,
    )
}

#[cfg(all(test, feature = "device"))]
mod tests {
    use super::client_format;
    use cpal::SampleFormat::*;

    #[test]
    fn formats_the_callback_cannot_read_are_requested_as_f32() {
        for native in [I24, U8, I8] {
            assert_eq!(client_format(native), F32, "{native}");
        }
        for native in [F32, I16, I32, U16] {
            assert_eq!(client_format(native), native);
        }
    }
}
