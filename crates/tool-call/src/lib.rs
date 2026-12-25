//! The receiver's side of the tool host's call protocol (docs/chat-mcp.md, 「How a call runs」), which every tool
//! bound to the receiver shares: the one request a placed executable is handed on standard input and the one
//! object it answers on standard output, the parts of the call's session record the tools read and the line they
//! read from it, what a call is answered with, and the manifest a tool's tests hold to its executable.

mod handed;
mod manifest;
mod session;

pub use bmo_app_call::{Answer, Asked, Content, PROTOCOL, arguments};
pub use handed::{Handed, answer_calls, answer_standard_io, read_handed, read_handed_with};
pub use manifest::{Entry, differences, input_schema};
pub use session::Session;
