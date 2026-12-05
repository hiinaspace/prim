//! The local realtime protocol (docs/room/VOICE.md; local API, provisional while every
//! client ships in the one `prim` binary).
//!
//! One `SOCK_SEQPACKET` message per [`RtMsg`], `type u8 || body`, little-endian, strict.
//! It carries only voice frames, listener poses and the lease handshake, so nothing on
//! it waits behind control traffic or bulk. Times are `mono_us`: CLOCK_MONOTONIC in
//! microseconds, the one clock domain shared by the daemon and its clients on a host.

use crate::ids::Key;
use crate::voice::VoiceEnvelope;
use crate::wire::{DecodeError, Reader, Writer};

pub const RT_PROTO: u16 = 1;
/// Largest message either side sends or accepts.
pub const RT_MAX_MESSAGE: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    /// Exclusive per daemon: captures, sends and renders voice.
    Voice = 1,
    /// Exclusive per daemon: the listener's head pose at the source rate.
    TrackingSource = 2,
}

impl Role {
    fn from_u8(v: u8) -> Result<Role, DecodeError> {
        match v {
            1 => Ok(Role::Voice),
            2 => Ok(Role::TrackingSource),
            k => Err(DecodeError::Kind(k)),
        }
    }
}

pub mod refuse {
    /// Another session holds the lease and `takeover` was 0.
    pub const BUSY: u8 = 1;
    pub const VERSION: u8 = 2;
    pub const BAD_HELLO: u8 = 3;
}

pub mod revoke {
    /// A newer session took the lease over.
    pub const TAKEOVER: u8 = 1;
    /// Nothing arrived within the lease TTL. Not fatal to a voice client: it reconnects.
    pub const EXPIRED: u8 = 2;
    /// The daemon ended the lease for a reason the client must not retry (reserved; nothing
    /// sends it yet). Fatal to a voice client, like `TAKEOVER`, and so is any unknown code.
    pub const POLICY: u8 = 3;
}

/// Bits of `RtMsg::VoiceReport::state`: what the voice client is doing, in its own words.
pub mod report_bits {
    /// The microphone is muted by the user (the capture stream may still run).
    pub const MUTED: u8 = 1 << 0;
    /// Playback is deafened.
    pub const DEAF: u8 = 1 << 1;
    /// The supervisor said a tracking-lease loss is not a reason to mute.
    pub const TRAY_LIVE: u8 = 1 << 2;
    /// Every audio device the current settings need is open and has called back. The
    /// voice client answers this itself: nothing else can know it.
    pub const AUDIO_OPEN: u8 = 1 << 3;
    /// Bits 4 and 5: why audio is not open (`AUDIO_*`), meaningful while `AUDIO_OPEN` is 0.
    pub const AUDIO_WHY_SHIFT: u8 = 4;
    pub const AUDIO_WHY_MASK: u8 = 0b11 << AUDIO_WHY_SHIFT;
    /// Starting, or opening a device the settings just asked for.
    pub const AUDIO_WHY_OPENING: u8 = 0;
    pub const AUDIO_WHY_OUTPUT: u8 = 1;
    pub const AUDIO_WHY_INPUT: u8 = 2;
    /// A device stopped answering or went away after it had been open.
    pub const AUDIO_WHY_LOST: u8 = 3;
    pub const ALL: u8 = MUTED | DEAF | TRAY_LIVE | AUDIO_OPEN | AUDIO_WHY_MASK;

    /// The line the room menu shows for `state`'s audio reason (empty when audio is open).
    pub fn audio_reason(state: u8) -> &'static str {
        if state & AUDIO_OPEN != 0 {
            return "";
        }
        match (state & AUDIO_WHY_MASK) >> AUDIO_WHY_SHIFT {
            AUDIO_WHY_OUTPUT => "no usable audio output (speakers)",
            AUDIO_WHY_INPUT => "no usable audio input (microphone)",
            AUDIO_WHY_LOST => "the audio device stopped responding",
            _ => "opening the audio devices",
        }
    }
}

/// The loopback test's states in `RtMsg::VoiceAudio::state` (the voice client's own words).
pub mod loopback {
    pub const IDLE: u8 = 0;
    pub const RECORDING: u8 = 1;
    pub const PLAYING: u8 = 2;
    /// The last test failed; `reason` says why. It stays until the next request.
    pub const FAILED: u8 = 3;
    /// The last test played back to its end (cancel and failure never read as this). It stays
    /// until the next request or a cancel.
    pub const DONE: u8 = 4;
    /// Longest reason carried (bytes).
    pub const REASON_MAX: usize = 120;
    /// The longest test a request may ask for, in seconds (bounds the voice client's memory).
    pub const MAX_SECONDS: u8 = 10;
    /// What a test of 0 seconds means.
    pub const DEFAULT_SECONDS: u8 = 4;
    pub fn name(state: u8) -> &'static str {
        match state {
            IDLE => "idle",
            RECORDING => "recording",
            PLAYING => "playing",
            DONE => "done",
            _ => "failed",
        }
    }
}

/// What a `VoiceAudioControl` asks of the loopback test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TestOp {
    /// Leave the test as it is.
    Leave,
    /// Stop a running test (idle afterwards; a failure is cleared).
    Cancel,
    /// Record this many seconds (0: the default) then play them back.
    Start { seconds: u8 },
    /// The requester is still here: keeps a running test's lease (it lapses about 3 s after
    /// the last start or renewal, and a recording nobody waits for is abandoned).
    Renew,
}

/// Gain in hundredths of a dB (`i16`); this value is silence (minus infinity).
pub const GAIN_SILENT: i16 = i16::MIN;
/// Longest device id carried (bytes). Longer ids are refused by the caller.
pub const DEVICE_ID_MAX: usize = 200;

/// What a `VoiceSetting` changes in the voice client. The client keeps the choice (its
/// per-profile `audio.json`) and answers with a `VoiceAudio` whose `refused` says why not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    /// The microphone to use (`None`: follow the system default), by backend id.
    Input(Option<String>),
    /// The speakers to use (`None`: follow the system default).
    Output(Option<String>),
    /// Master gain on everyone's received voice, in hundredths of a dB (`GAIN_SILENT`: off).
    VoiceGain(i16),
    /// Gain on one member's received voice, same unit.
    PersonGain(Key, i16),
    /// List the devices again now (the client also looks every second or so).
    Rescan,
}

/// The microphone level as the client measured it: RMS and peak in hundredths of a dBFS
/// over its last ~50 ms window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MicLevel {
    pub rms_cdb: i16,
    pub peak_cdb: i16,
}

pub mod peer_flags {
    /// Connected, a member, and advertised the voice capability.
    pub const CONNECTED: u8 = 1 << 0;
    pub const LISTENING: u8 = 1 << 1;
    pub const MIC: u8 = 1 << 2;
}

/// Listener pose: metres and a unit quaternion (x, y, z, w), Godot convention
/// (−Z forward, +Y up, right-handed), in the room's seat frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub pos: [f32; 3],
    pub rot: [f32; 4],
}

#[derive(Clone, Debug, PartialEq)]
pub enum RtMsg {
    // client -> daemon
    Hello {
        proto: u16,
        role: Role,
        takeover: bool,
        /// Voice: the stream incarnation the client will send. Tracking: 0.
        incarnation: u32,
        /// `voice::voice_state` bits.
        flags: u8,
    },
    VoiceOut {
        /// When the client handed the packet to the socket.
        sent_mono_us: u64,
        env: VoiceEnvelope,
    },
    PoseOut {
        source_mono_us: u64,
        seq: u32,
        pose: Pose,
    },
    Keepalive,
    SetState {
        flags: u8,
        incarnation: u32,
    },
    /// Voice client -> daemon: the client's own mic / deaf / tray_live state after it
    /// applied a `VoiceControl` (or changed by itself), sent right after the `SetState`
    /// that carries the wire flags. `ack` is the `req` of the `VoiceControl` it answers,
    /// 0 when unsolicited. The daemon keeps the last one for `voice-status`.
    VoiceReport {
        ack: u32,
        /// `report_bits`.
        state: u8,
    },
    /// Voice client -> daemon: what only the client knows about its microphone and the
    /// loopback test. Sent right before every `VoiceReport` and after every
    /// `VoiceAudioControl`; `ack` is that request's `req` (0: otherwise). `mic` is absent
    /// (not zero) while no microphone stream is delivering samples.
    VoiceAudio {
        ack: u32,
        mic: Option<MicLevel>,
        /// `loopback::*`.
        state: u8,
        /// Seconds into the recording / playback, and its length, in tenths of a second.
        t_ds: u16,
        of_ds: u16,
        /// Why the test failed (empty unless `state` is `FAILED`).
        reason: String,
        /// Why the request this answers (`ack` != 0) was not taken, e.g. a test already runs.
        /// The state is whatever it was; empty when the request was taken.
        refused: String,
    },
    // daemon -> client
    Welcome {
        proto: u16,
        self_key: Key,
        lease_ttl_ms: u32,
        session: u64,
    },
    Refused {
        reason: u8,
    },
    VoiceIn {
        from: Key,
        /// Stamped at the daemon's datagram receive.
        received_at_mono_us: u64,
        env: VoiceEnvelope,
    },
    Listener {
        source_mono_us: u64,
        forwarded_mono_us: u64,
        seq: u32,
        pose: Pose,
    },
    Peer {
        key: Key,
        flags: u8,
        incarnation: u32,
    },
    Revoked {
        reason: u8,
    },
    /// Daemon -> voice client: change mic / deaf / tray_live. `None` leaves a field as
    /// it is. `req` is nonzero and is echoed in the `VoiceReport` that answers.
    VoiceControl {
        req: u32,
        /// `Some(true)`: microphone live (unmuted).
        mic: Option<bool>,
        /// `Some(true)`: deafened.
        deaf: Option<bool>,
        tray_live: Option<bool>,
    },
    /// Daemon -> voice client: hold the microphone open for a level meter even while muted
    /// (`monitor`: a lease that lapses unless renewed), and start or cancel the loopback test.
    /// `req` is nonzero and is echoed in the `VoiceAudio` that answers.
    VoiceAudioControl {
        req: u32,
        monitor: Option<bool>,
        test: TestOp,
    },
    /// Daemon -> voice client: change a device choice or a gain. `req` is nonzero and is
    /// echoed in the `VoiceAudio` that answers (`refused` empty: taken).
    VoiceSetting {
        req: u32,
        setting: Setting,
    },
    /// Daemon -> voice client: whether a `tracking_source` lease is held now. Sent when
    /// the voice lease starts and on every change.
    TrackingLease {
        held: bool,
    },
}

fn tri(v: Option<bool>) -> u8 {
    match v {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

fn untri(b: u8) -> Result<Option<bool>, DecodeError> {
    match b {
        0 => Ok(None),
        1 => Ok(Some(false)),
        2 => Ok(Some(true)),
        _ => Err(DecodeError::Field("tri-state")),
    }
}

fn put_pose(w: &mut Writer, p: &Pose) {
    for v in p.pos.iter().chain(p.rot.iter()) {
        w.u32(v.to_bits());
    }
}

fn get_pose(r: &mut Reader) -> Result<Pose, DecodeError> {
    let mut f = [0f32; 7];
    for v in f.iter_mut() {
        *v = f32::from_bits(r.u32()?);
        if !v.is_finite() {
            return Err(DecodeError::Field("non-finite pose"));
        }
    }
    Ok(Pose {
        pos: [f[0], f[1], f[2]],
        rot: [f[3], f[4], f[5], f[6]],
    })
}

impl RtMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        match self {
            RtMsg::Hello {
                proto,
                role,
                takeover,
                incarnation,
                flags,
            } => {
                w.u8(0x01)
                    .u16(*proto)
                    .u8(*role as u8)
                    .u8(*takeover as u8)
                    .u32(*incarnation)
                    .u8(*flags);
            }
            RtMsg::VoiceOut { sent_mono_us, env } => {
                w.u8(0x02).u64(*sent_mono_us);
                env.encode_into(&mut w);
            }
            RtMsg::PoseOut {
                source_mono_us,
                seq,
                pose,
            } => {
                w.u8(0x03).u64(*source_mono_us).u32(*seq);
                put_pose(&mut w, pose);
            }
            RtMsg::Keepalive => {
                w.u8(0x04);
            }
            RtMsg::SetState { flags, incarnation } => {
                w.u8(0x05).u8(*flags).u32(*incarnation);
            }
            RtMsg::VoiceReport { ack, state } => {
                w.u8(0x06).u32(*ack).u8(*state);
            }
            RtMsg::VoiceAudio {
                ack,
                mic,
                state,
                t_ds,
                of_ds,
                reason,
                refused,
            } => {
                let (present, rms, peak) = match mic {
                    Some(m) => (1u8, m.rms_cdb, m.peak_cdb),
                    None => (0u8, 0, 0),
                };
                // Cut on a char boundary: the reason is for people and may not be exact.
                let cut = |t: &String| {
                    let mut n = t.len().min(loopback::REASON_MAX);
                    while !t.is_char_boundary(n) {
                        n -= 1;
                    }
                    n
                };
                let n = cut(reason);
                w.u8(0x07)
                    .u32(*ack)
                    .u8(present)
                    .u16(rms as u16)
                    .u16(peak as u16)
                    .u8(*state)
                    .u16(*t_ds)
                    .u16(*of_ds)
                    .bytes8(&reason.as_bytes()[..n])
                    .bytes8(&refused.as_bytes()[..cut(refused)]);
            }
            RtMsg::Welcome {
                proto,
                self_key,
                lease_ttl_ms,
                session,
            } => {
                w.u8(0x81)
                    .u16(*proto)
                    .raw(&self_key.0)
                    .u32(*lease_ttl_ms)
                    .u64(*session);
            }
            RtMsg::Refused { reason } => {
                w.u8(0x82).u8(*reason);
            }
            RtMsg::VoiceIn {
                from,
                received_at_mono_us,
                env,
            } => {
                w.u8(0x83).raw(&from.0).u64(*received_at_mono_us);
                env.encode_into(&mut w);
            }
            RtMsg::Listener {
                source_mono_us,
                forwarded_mono_us,
                seq,
                pose,
            } => {
                w.u8(0x84)
                    .u64(*source_mono_us)
                    .u64(*forwarded_mono_us)
                    .u32(*seq);
                put_pose(&mut w, pose);
            }
            RtMsg::Peer {
                key,
                flags,
                incarnation,
            } => {
                w.u8(0x85).raw(&key.0).u8(*flags).u32(*incarnation);
            }
            RtMsg::Revoked { reason } => {
                w.u8(0x86).u8(*reason);
            }
            RtMsg::VoiceControl {
                req,
                mic,
                deaf,
                tray_live,
            } => {
                w.u8(0x87)
                    .u32(*req)
                    .u8(tri(*mic))
                    .u8(tri(*deaf))
                    .u8(tri(*tray_live));
            }
            RtMsg::TrackingLease { held } => {
                w.u8(0x88).u8(*held as u8);
            }
            RtMsg::VoiceAudioControl { req, monitor, test } => {
                let (op, secs) = match test {
                    TestOp::Leave => (0u8, 0u8),
                    TestOp::Cancel => (1, 0),
                    TestOp::Start { seconds } => (2, *seconds),
                    TestOp::Renew => (3, 0),
                };
                w.u8(0x89).u32(*req).u8(tri(*monitor)).u8(op).u8(secs);
            }
            RtMsg::VoiceSetting { req, setting } => {
                w.u8(0x8A).u32(*req);
                match setting {
                    Setting::Input(id) => {
                        w.u8(1).bytes8(id.as_deref().unwrap_or("").as_bytes());
                    }
                    Setting::Output(id) => {
                        w.u8(2).bytes8(id.as_deref().unwrap_or("").as_bytes());
                    }
                    Setting::VoiceGain(g) => {
                        w.u8(3).u16(*g as u16);
                    }
                    Setting::PersonGain(k, g) => {
                        w.u8(4).raw(&k.0).u16(*g as u16);
                    }
                    Setting::Rescan => {
                        w.u8(5);
                    }
                }
            }
        }
        w.finish()
    }

    pub fn decode(b: &[u8]) -> Result<RtMsg, DecodeError> {
        if b.len() > RT_MAX_MESSAGE {
            return Err(DecodeError::TooLarge("rt message"));
        }
        let mut r = Reader::new(b);
        let m = match r.u8()? {
            0x01 => {
                let proto = r.u16()?;
                let role = Role::from_u8(r.u8()?)?;
                let takeover = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(DecodeError::Field("takeover")),
                };
                RtMsg::Hello {
                    proto,
                    role,
                    takeover,
                    incarnation: r.u32()?,
                    flags: r.u8()?,
                }
            }
            0x02 => RtMsg::VoiceOut {
                sent_mono_us: r.u64()?,
                env: VoiceEnvelope::decode_from(&mut r)?,
            },
            0x03 => RtMsg::PoseOut {
                source_mono_us: r.u64()?,
                seq: r.u32()?,
                pose: get_pose(&mut r)?,
            },
            0x04 => RtMsg::Keepalive,
            0x05 => RtMsg::SetState {
                flags: r.u8()?,
                incarnation: r.u32()?,
            },
            0x06 => {
                let ack = r.u32()?;
                let state = r.u8()?;
                if state & !report_bits::ALL != 0 {
                    return Err(DecodeError::Field("voice report bits"));
                }
                RtMsg::VoiceReport { ack, state }
            }
            0x07 => {
                let ack = r.u32()?;
                let present = r.u8()?;
                let rms_cdb = r.u16()? as i16;
                let peak_cdb = r.u16()? as i16;
                let mic = match present {
                    0 if rms_cdb == 0 && peak_cdb == 0 => None,
                    1 => Some(MicLevel { rms_cdb, peak_cdb }),
                    _ => return Err(DecodeError::Field("mic level")),
                };
                let state = r.u8()?;
                if state > loopback::DONE {
                    return Err(DecodeError::Field("loopback state"));
                }
                let t_ds = r.u16()?;
                let of_ds = r.u16()?;
                let mut text = || -> Result<String, DecodeError> {
                    Ok(std::str::from_utf8(r.bytes8(loopback::REASON_MAX, "loopback reason")?)
                        .map_err(|_| DecodeError::Field("loopback reason"))?
                        .to_string())
                };
                let reason = text()?;
                let refused = text()?;
                RtMsg::VoiceAudio {
                    ack,
                    mic,
                    state,
                    t_ds,
                    of_ds,
                    reason,
                    refused,
                }
            }
            0x81 => RtMsg::Welcome {
                proto: r.u16()?,
                self_key: Key(r.array()?),
                lease_ttl_ms: r.u32()?,
                session: r.u64()?,
            },
            0x82 => RtMsg::Refused { reason: r.u8()? },
            0x83 => RtMsg::VoiceIn {
                from: Key(r.array()?),
                received_at_mono_us: r.u64()?,
                env: VoiceEnvelope::decode_from(&mut r)?,
            },
            0x84 => RtMsg::Listener {
                source_mono_us: r.u64()?,
                forwarded_mono_us: r.u64()?,
                seq: r.u32()?,
                pose: get_pose(&mut r)?,
            },
            0x85 => RtMsg::Peer {
                key: Key(r.array()?),
                flags: r.u8()?,
                incarnation: r.u32()?,
            },
            0x86 => RtMsg::Revoked { reason: r.u8()? },
            0x87 => {
                let req = r.u32()?;
                if req == 0 {
                    return Err(DecodeError::Field("voice control req"));
                }
                RtMsg::VoiceControl {
                    req,
                    mic: untri(r.u8()?)?,
                    deaf: untri(r.u8()?)?,
                    tray_live: untri(r.u8()?)?,
                }
            }
            0x88 => RtMsg::TrackingLease {
                held: match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(DecodeError::Field("held")),
                },
            },
            0x89 => {
                let req = r.u32()?;
                if req == 0 {
                    return Err(DecodeError::Field("voice audio control req"));
                }
                let monitor = untri(r.u8()?)?;
                let op = r.u8()?;
                let seconds = r.u8()?;
                let test = match (op, seconds) {
                    (0, 0) => TestOp::Leave,
                    (1, 0) => TestOp::Cancel,
                    (3, 0) => TestOp::Renew,
                    (2, s) if s <= loopback::MAX_SECONDS => TestOp::Start { seconds: s },
                    _ => return Err(DecodeError::Field("test op")),
                };
                RtMsg::VoiceAudioControl { req, monitor, test }
            }
            0x8A => {
                let req = r.u32()?;
                if req == 0 {
                    return Err(DecodeError::Field("voice setting req"));
                }
                let dev = |r: &mut Reader| -> Result<Option<String>, DecodeError> {
                    let b = r.bytes8(DEVICE_ID_MAX, "device id")?;
                    let t = std::str::from_utf8(b).map_err(|_| DecodeError::Field("device id"))?;
                    Ok((!t.is_empty()).then(|| t.to_string()))
                };
                let setting = match r.u8()? {
                    1 => Setting::Input(dev(&mut r)?),
                    2 => Setting::Output(dev(&mut r)?),
                    3 => Setting::VoiceGain(r.u16()? as i16),
                    4 => Setting::PersonGain(Key(r.array()?), r.u16()? as i16),
                    5 => Setting::Rescan,
                    _ => return Err(DecodeError::Field("setting")),
                };
                RtMsg::VoiceSetting { req, setting }
            }
            k => return Err(DecodeError::Kind(k)),
        };
        r.end()?;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voice::CODEC_OPUS_48K_MONO;

    #[test]
    fn every_message_round_trips() {
        let env = VoiceEnvelope {
            codec: CODEC_OPUS_48K_MONO,
            incarnation: 3,
            seq: 1,
            timestamp: 960,
            flags: 0,
            payload: vec![1, 2, 3],
        };
        let pose = Pose {
            pos: [0.0, 1.6, 0.0],
            rot: [0.0, 0.0, 0.0, 1.0],
        };
        let k = Key([7; 32]);
        for m in [
            RtMsg::Hello {
                proto: RT_PROTO,
                role: Role::Voice,
                takeover: true,
                incarnation: 9,
                flags: 3,
            },
            RtMsg::VoiceOut {
                sent_mono_us: 5,
                env: env.clone(),
            },
            RtMsg::PoseOut {
                source_mono_us: 6,
                seq: 2,
                pose,
            },
            RtMsg::Keepalive,
            RtMsg::SetState {
                flags: 1,
                incarnation: 4,
            },
            RtMsg::Welcome {
                proto: 1,
                self_key: k,
                lease_ttl_ms: 2000,
                session: 11,
            },
            RtMsg::Refused { reason: 1 },
            RtMsg::VoiceIn {
                from: k,
                received_at_mono_us: 8,
                env,
            },
            RtMsg::Listener {
                source_mono_us: 1,
                forwarded_mono_us: 2,
                seq: 3,
                pose,
            },
            RtMsg::Peer {
                key: k,
                flags: 7,
                incarnation: 5,
            },
            RtMsg::Revoked { reason: 2 },
            RtMsg::VoiceReport {
                ack: 7,
                state: report_bits::MUTED | report_bits::TRAY_LIVE,
            },
            RtMsg::VoiceControl {
                req: 9,
                mic: Some(false),
                deaf: None,
                tray_live: Some(true),
            },
            RtMsg::TrackingLease { held: true },
            RtMsg::VoiceAudioControl {
                req: 4,
                monitor: Some(true),
                test: TestOp::Start { seconds: 4 },
            },
            RtMsg::VoiceAudioControl {
                req: 5,
                monitor: None,
                test: TestOp::Cancel,
            },
            RtMsg::VoiceAudioControl {
                req: 6,
                monitor: Some(false),
                test: TestOp::Renew,
            },
            RtMsg::VoiceSetting { req: 1, setting: Setting::Input(Some("pulse:alsa_input.usb-X".into())) },
            RtMsg::VoiceSetting { req: 2, setting: Setting::Output(None) },
            RtMsg::VoiceSetting { req: 3, setting: Setting::VoiceGain(-600) },
            RtMsg::VoiceSetting { req: 4, setting: Setting::VoiceGain(GAIN_SILENT) },
            RtMsg::VoiceSetting { req: 5, setting: Setting::PersonGain(k, 300) },
            RtMsg::VoiceSetting { req: 6, setting: Setting::Rescan },
            RtMsg::VoiceAudio {
                ack: 4,
                mic: Some(MicLevel {
                    rms_cdb: -2310,
                    peak_cdb: -1000,
                }),
                state: loopback::RECORDING,
                t_ds: 12,
                of_ds: 40,
                reason: String::new(),
                refused: "a test is already running".into(),
            },
            RtMsg::VoiceAudio {
                ack: 0,
                mic: None,
                state: loopback::DONE,
                t_ds: 40,
                of_ds: 40,
                reason: String::new(),
                refused: String::new(),
            },
            RtMsg::VoiceAudio {
                ack: 0,
                mic: None,
                state: loopback::FAILED,
                t_ds: 0,
                of_ds: 0,
                reason: "no microphone".into(),
                refused: String::new(),
            },
        ] {
            let b = m.encode();
            assert_eq!(RtMsg::decode(&b).unwrap(), m);
            let mut t = b.clone();
            t.push(0);
            assert!(RtMsg::decode(&t).is_err());
        }
    }

    #[test]
    fn control_messages_are_strict() {
        // unknown tri-state, req 0, unknown report bits, held other than 0/1
        for bad in [
            vec![0x87, 1, 0, 0, 0, 3, 0, 0],
            vec![0x87, 0, 0, 0, 0, 1, 0, 0],
            vec![0x87, 1, 0, 0, 0, 0, 0, 9],
            vec![0x06, 0, 0, 0, 0, 0x40],
            vec![0x88, 2],
            vec![0x88],
            vec![0x87, 1, 0, 0, 0, 1, 1],
            // audio control: req 0, unknown op, a seconds value on a cancel, too long a test
            vec![0x89, 0, 0, 0, 0, 0, 0, 0],
            vec![0x89, 1, 0, 0, 0, 0, 4, 0],
            vec![0x89, 1, 0, 0, 0, 0, 3, 2],
            vec![0x89, 1, 0, 0, 0, 0, 1, 4],
            vec![0x89, 1, 0, 0, 0, 0, 2, 11],
            // setting: req 0, unknown setting, a device id that is not text, a gain cut short, trailing byte on a rescan
            vec![0x8A, 0, 0, 0, 0, 5],
            vec![0x8A, 1, 0, 0, 0, 9],
            vec![0x8A, 1, 0, 0, 0, 1, 1, 0xff],
            vec![0x8A, 1, 0, 0, 0, 3, 7],
            vec![0x8A, 1, 0, 0, 0, 5, 0],
            // audio report: absent level with numbers, unknown state, a reason that is not text
            vec![0x07, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            vec![0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0],
            vec![0x07, 0, 0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 1, 0xff],
        ] {
            assert!(RtMsg::decode(&bad).is_err(), "{bad:?}");
        }
        // old kinds are untouched: 0x05 still carries exactly flags + incarnation
        let m = RtMsg::SetState {
            flags: 3,
            incarnation: 4,
        };
        assert_eq!(m.encode(), vec![0x05, 3, 4, 0, 0, 0]);
        // the three tri-state values and their wire bytes
        let b = RtMsg::VoiceControl {
            req: 1,
            mic: Some(true),
            deaf: Some(false),
            tray_live: None,
        }
        .encode();
        assert_eq!(b, vec![0x87, 1, 0, 0, 0, 2, 1, 0]);
    }
}
