//! Built-in Rust modules: used when the logic cannot be straight-line substitution.
pub mod backups;
pub mod disko;
pub mod firewall;
pub mod guest;
pub mod host;
pub mod import;
pub mod incus;
pub mod nix_ld;
pub mod os;
pub mod package;
pub mod postgres;
pub mod raw_nix;
pub mod resolved;
pub mod service;
pub mod ssh_client;

use crate::Registry;

/// Register every built-in. Called at startup before scanning modules/ for declarative ones.
pub fn register_builtins(reg: &mut Registry) {
    let _ = reg.register(Box::new(host::Host::new()));
    let _ = reg.register(Box::new(postgres::Postgres::new()));
    let _ = reg.register(Box::new(backups::Backups::new()));
    let _ = reg.register(Box::new(raw_nix::RawNixModule::new()));
    let _ = reg.register(Box::new(package::PackageModule::new()));
    let _ = reg.register(Box::new(disko::Disko::new()));
    let _ = reg.register(Box::new(incus::Incus::new()));
    let _ = reg.register(Box::new(os::Os::new()));
    let _ = reg.register(Box::new(guest::Guest::new()));
    let _ = reg.register(Box::new(nix_ld::NixLd::new()));
    let _ = reg.register(Box::new(import::Import::new()));
    let _ = reg.register(Box::new(firewall::Firewall::new()));
    let _ = reg.register(Box::new(resolved::Resolved::new()));
    let _ = reg.register(Box::new(service::Service::new()));
    let _ = reg.register(Box::new(ssh_client::SshClient::new()));
    // ... more as they land.
}
