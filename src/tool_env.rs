//! Where the receiver's tools find it (docs/boundary-api.md, 「Its tools」): the data root's env file, the
//! service's base address and token written into it from the configuration, readable by the user alone and
//! rewritten only where it would change.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::config::Config;

pub use bmo_app_settings::Written;

/// The env file under the data root the tools read the receiver's address and token from.
pub const ENV_FILE: &str = "env/receiver.env";

/// The variable naming the receiver's base address.
pub const ADDRESS_VARIABLE: &str = "RECEIVER_ADDRESS";

/// The variable naming the bearer token the receiver takes.
pub const TOKEN_VARIABLE: &str = "RECEIVER_TOKEN";

/// The base address a tool on this machine reaches the service at: its listen address over `http://`, an
/// unspecified host answered as the loopback one; a listen address naming a host by name stands as it is.
pub fn base_address(listen: &str) -> String {
  let listen = listen.trim();
  let Ok(mut address) = listen.parse::<SocketAddr>() else {
    return format!("http://{listen}");
  };

  if address.ip().is_unspecified() {
    address.set_ip(match address.ip() {
      IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
      IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
    });
  }

  format!("http://{address}")
}

/// The env file written under the configured data root, where it would change; nothing is written where a value
/// cannot stand in it.
pub fn write_env(config: &Config) -> Result<Written, String> {
  let address = base_address(&config.listen);

  bmo_app_settings::write_env(
    &config.data_root,
    ENV_FILE,
    (ADDRESS_VARIABLE, &address),
    (TOKEN_VARIABLE, &config.token),
  )
}
