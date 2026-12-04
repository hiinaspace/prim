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

/// 2: versioned voice control (`VoiceCmd`, `VoiceReport` versions), wiring round 4.
pub const RT_PROTO: u16 = 2;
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
    pub const ALL: u8 = MUTED | DEAF | TRAY_LIVE;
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
    ///
    /// The voice process is the authority for mic and deafen (docs/room/VOICE-CONTROL.md):
    /// `mic_ver` / `deaf_ver` are its versions of each, which an Unmute / Undeafen must
    /// name to be applied. Each is `incarnation << 31 | n` with `n` from 1, so a version
    /// never repeats across voice processes and stays below 2^63.
    VoiceReport {
        ack: u32,
        /// `report_bits`.
        state: u8,
        mic_ver: u64,
        deaf_ver: u64,
        /// The command `ack` answers was refused (stale version): nothing changed.
        refused: bool,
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
    /// Daemon -> voice client: one change of mic, deafen or tray_live. `req` is nonzero
    /// and is echoed in the `VoiceReport` that answers.
    VoiceControl {
        req: u32,
        cmd: VoiceCmd,
    },
    /// Daemon -> voice client: whether a `tracking_source` lease is held now. Sent when
    /// the voice lease starts and on every change.
    TrackingLease {
        held: bool,
    },
}

/// One voice control command. Mic and deafen are separate commands and never carry the
/// other field. A Mute (`live: false`) and a Deafen (`on: true`) always apply; an Unmute /
/// Undeafen applies only when `expect` is the version voice holds now (the one the sender
/// last saw), and is refused otherwise. `expect` is ignored for a Mute / Deafen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceCmd {
    Mic { live: bool, expect: u64 },
    Deaf { on: bool, expect: u64 },
    TrayLive(bool),
}

impl VoiceCmd {
    fn parts(&self) -> (u8, bool, u64) {
        match *self {
            VoiceCmd::Mic { live, expect } => (1, live, expect),
            VoiceCmd::Deaf { on, expect } => (2, on, expect),
            VoiceCmd::TrayLive(v) => (3, v, 0),
        }
    }
}

fn bool_byte(b: u8, what: &'static str) -> Result<bool, DecodeError> {
    match b {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(DecodeError::Field(what)),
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
            RtMsg::VoiceReport {
                ack,
                state,
                mic_ver,
                deaf_ver,
                refused,
            } => {
                w.u8(0x06)
                    .u32(*ack)
                    .u8(*state)
                    .u64(*mic_ver)
                    .u64(*deaf_ver)
                    .u8(*refused as u8);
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
            RtMsg::VoiceControl { req, cmd } => {
                let (kind, value, expect) = cmd.parts();
                w.u8(0x87).u32(*req).u8(kind).u8(value as u8).u64(expect);
            }
            RtMsg::TrackingLease { held } => {
                w.u8(0x88).u8(*held as u8);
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
                RtMsg::VoiceReport {
                    ack,
                    state,
                    mic_ver: r.u64()?,
                    deaf_ver: r.u64()?,
                    refused: bool_byte(r.u8()?, "refused")?,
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
                let kind = r.u8()?;
                let value = bool_byte(r.u8()?, "voice control value")?;
                let expect = r.u64()?;
                let cmd = match kind {
                    1 => VoiceCmd::Mic { live: value, expect },
                    2 => VoiceCmd::Deaf { on: value, expect },
                    3 if expect == 0 => VoiceCmd::TrayLive(value),
                    3 => return Err(DecodeError::Field("tray_live expect")),
                    _ => return Err(DecodeError::Field("voice control kind")),
                };
                RtMsg::VoiceControl { req, cmd }
            }
            0x88 => RtMsg::TrackingLease {
                held: match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(DecodeError::Field("held")),
                },
            },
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
                mic_ver: (5 << 31) | 3,
                deaf_ver: (5 << 31) | 1,
                refused: true,
            },
            RtMsg::VoiceControl {
                req: 9,
                cmd: VoiceCmd::Mic { live: true, expect: (5 << 31) | 3 },
            },
            RtMsg::VoiceControl {
                req: 9,
                cmd: VoiceCmd::Deaf { on: false, expect: 1 },
            },
            RtMsg::VoiceControl {
                req: 9,
                cmd: VoiceCmd::TrayLive(true),
            },
            RtMsg::TrackingLease { held: true },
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
        // unknown kind, req 0, value other than 0/1, tray_live with an expect, unknown
        // report bits, refused other than 0/1, held other than 0/1, short messages
        let z8 = [0u8; 8];
        let ctl = |req: u8, kind: u8, value: u8, expect: [u8; 8]| {
            let mut v = vec![0x87, req, 0, 0, 0, kind, value];
            v.extend_from_slice(&expect);
            v
        };
        let report = |state: u8, refused: u8| {
            let mut v = vec![0x06, 1, 0, 0, 0, state];
            v.extend_from_slice(&[0u8; 16]);
            v.push(refused);
            v
        };
        for bad in [
            ctl(1, 0, 0, z8),
            ctl(1, 4, 0, z8),
            ctl(0, 1, 0, z8),
            ctl(1, 1, 2, z8),
            ctl(1, 3, 1, [1, 0, 0, 0, 0, 0, 0, 0]),
            ctl(1, 1, 1, z8)[..14].to_vec(),
            report(8, 0),
            report(0, 2),
            report(0, 0)[..22].to_vec(),
            vec![0x88, 2],
            vec![0x88],
        ] {
            assert!(RtMsg::decode(&bad).is_err(), "{bad:?}");
        }
        // old kinds are untouched: 0x05 still carries exactly flags + incarnation
        let m = RtMsg::SetState {
            flags: 3,
            incarnation: 4,
        };
        assert_eq!(m.encode(), vec![0x05, 3, 4, 0, 0, 0]);
        // a versioned Unmute and its wire bytes
        let b = RtMsg::VoiceControl {
            req: 1,
            cmd: VoiceCmd::Mic { live: true, expect: 0x0102 },
        }
        .encode();
        assert_eq!(b, vec![0x87, 1, 0, 0, 0, 1, 1, 2, 1, 0, 0, 0, 0, 0, 0]);
    }
}
