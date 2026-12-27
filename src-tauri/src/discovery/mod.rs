//! How the phone finds this computer and connects to it.
//!
//! The phone first gets our address from the pairing QR (`oconn.addr`) and
//! connects in; [`qr_probe`] builds that QR and runs the connection. When our
//! address changes later (Wi-Fi to USB cable and back), [`lan`] tells it.

pub mod lan;
pub mod qr_probe;
