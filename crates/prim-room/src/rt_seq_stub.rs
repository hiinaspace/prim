//! Windows: the realtime voice lane's socket layer is not written yet (round W2), so the
//! sockets cannot be opened. The daemon runs without the lane (`prim room` passes no
//! `--rt-socket` on this platform) and `prim voice` reports that voice is unavailable.

use std::io;
use std::path::Path;

use room_core::rt::RtMsg;

fn unsupported() -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, "the realtime voice socket is not available on Windows yet")
}

/// One connected realtime endpoint (never constructed here).
pub struct SeqSocket(());

impl SeqSocket {
    pub fn connect(_: &Path) -> io::Result<SeqSocket> {
        Err(unsupported())
    }

    pub async fn recv_raw(&self) -> io::Result<Option<Vec<u8>>> {
        Err(unsupported())
    }

    pub async fn recv_msg(&self) -> io::Result<Option<RtMsg>> {
        Err(unsupported())
    }

    pub async fn send_msg(&self, _: &RtMsg) -> io::Result<()> {
        Err(unsupported())
    }

    pub fn try_send_msg(&self, _: &RtMsg) -> io::Result<bool> {
        Err(unsupported())
    }
}

pub(crate) struct SeqListener(());

pub(crate) struct ListenerFd(());

pub(crate) fn bind_listener(_: &Path) -> io::Result<ListenerFd> {
    Err(unsupported())
}

impl SeqListener {
    pub(crate) fn register(_: ListenerFd) -> io::Result<SeqListener> {
        Err(unsupported())
    }

    pub(crate) async fn accept(&self) -> io::Result<SeqSocket> {
        Err(unsupported())
    }
}

pub(crate) struct Writable<'a>(std::marker::PhantomData<&'a ()>);

impl SeqSocket {
    pub(crate) async fn writable(&self) -> io::Result<Writable<'_>> {
        Err(unsupported())
    }
}

impl Writable<'_> {
    pub(crate) fn try_send(&mut self, _: &[u8]) -> Option<io::Result<()>> {
        Some(Err(unsupported()))
    }
}
