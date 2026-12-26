//! Every buffer this crate allocates, in one place. All of them live on the host's heap while a
//! session runs and are freed by `Sync_Stop`; the crate's static memory is the service handle,
//! the panic message buffer and the tap pointer (see the README).

/// The largest server message the client accepts: one WebSocket message carries one Sync packet,
/// and a TICK holds every spawn, update and event of a server tick. The worst tick is the
/// own occupant spawning with four full 4096-byte views (about 16.7 KiB) plus three other
/// occupants (about 0.3 KiB each). A larger message ends the session with a "connection lost"
/// record that names this limit.
pub const RX_MESSAGE: usize = 20 * 1024;

/// Room behind the assembled message for frame headers and one control frame (at most 135
/// bytes) that arrive before the message is handed over.
pub const RX_SLACK: usize = 256;

/// Bytes queued for sending and not yet accepted by the socket. One COMMANDS message holds every
/// command of a frame: a game sends at most one 4096-byte action or one 256-byte status per
/// frame in practice. Exceeding it ends the session with a "connection lost" record that names
/// this limit, like a full send buffer in the engine.
pub const TX_LIMIT: usize = 12 * 1024;

/// Extra send room for the control frames that must always fit (pong, close).
pub const TX_CONTROL: usize = 256;

/// `recv` calls per pump. With the socket drained each frame this bounds the work per call.
pub const MAX_RECV_CALLS: usize = 8;

/// Server messages decoded per pump; the rest wait in the receive buffer for the next frame.
pub const MAX_MESSAGES: usize = 16;
