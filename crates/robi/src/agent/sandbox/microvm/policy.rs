//! The network policy for one VM, from the settings and the call. Pure.
//!
//! The policy is fixed when the VM boots: neither the CLI nor the SDK can
//! change it on a running sandbox (spike S6). So the policy is part of the VM's
//! identity, and an approved `network: "unrestricted"` call recreates the VM
//! once with `public` and keeps it for the rest of the session (decided
//! 2026-12-09). A session never goes back to `none` until it ends.
//!
//! Only two postures exist, `none` and `public`. Microsandbox's `host` and `all`
//! reach a listener bound to the host's loopback (S6), which would expose
//! `robi-api` on `:1431`, and a sandbox that can reach the API can approve its
//! own escalations. Whatever the posture, the destinations in [`ALWAYS_DENIED`]
//! are denied, so a later release changing what `public` means does not matter.

use crate::agent::sandbox::container::config::Config;
use crate::agent::sandbox::profile::NetworkMode;
use crate::domain::settings::keys;

use super::shares::Refusal;

/// What the guest may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Egress {
    /// No network device at all.
    None,
    /// The public internet, minus [`ALWAYS_DENIED`].
    Public,
}

/// A destination group that is denied under every [`Egress`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    /// Loopback of the guest's gateway: the host's own interfaces, including
    /// `robi-api` on `127.0.0.1:1431`.
    Host,
    Loopback,
    /// RFC 1918, ULA, and the other private ranges.
    Private,
    LinkLocal,
    /// Cloud metadata endpoints, `169.254.169.254` among them.
    Metadata,
}

/// Denied in every row, tested from the guest and from an inner container.
pub const ALWAYS_DENIED: [Denied; 5] = [
    Denied::Host,
    Denied::Loopback,
    Denied::Private,
    Denied::LinkLocal,
    Denied::Metadata,
];

/// The resolved policy: the posture, and the denies that come with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    pub egress: Egress,
}

impl Policy {
    pub fn denied(self) -> &'static [Denied] {
        &ALWAYS_DENIED
    }
}

/// The policy for one call.
///
/// `granted` is the session's recorded approval: once an unrestricted call was
/// approved, the VM keeps `public` through reaps and recreations.
pub fn resolve(config: &Config, network: NetworkMode, granted: bool) -> Policy {
    let open = config.network_open || granted || network == NetworkMode::Unrestricted;
    Policy {
        egress: if open { Egress::Public } else { Egress::None },
    }
}

/// Refuses the settings this mechanism cannot honour, before anything boots.
///
/// `services` and `service_network` name hosts on the Docker network of the
/// `container` mechanism. Nothing on the host is reachable here.
///
/// An image reference that names a host path is refused: see [`check_image`].
/// [`Config::image`] is the container's and is never booted, so it is not
/// checked here.
pub fn check_config(config: &Config) -> Result<(), Refusal> {
    if !(config.services.is_empty() && config.service_network.is_none()) {
        return Err(Refusal::ServicesDeclared);
    }
    match config.microvm_image.reference() {
        Some(reference) => check_image(reference),
        None => Ok(()),
    }
}

/// Refuses an image string that microsandbox would read as a host path.
///
/// `SandboxBuilder::image` turns such a string into a host directory bound as
/// the guest's root filesystem, or a host file booted as its disk. Either is a
/// host export outside the share table, where none of its refusals run, to a
/// guest where the agent is root. Only a registry reference may reach it.
/// `config::resolve` refuses the same strings; this is the microVM's own check.
pub fn check_image(image: &str) -> Result<(), Refusal> {
    if keys::looks_like_host_path(image) {
        Err(Refusal::ImagePath(image.to_owned()))
    } else {
        Ok(())
    }
}

/// What the tool result says when this call opened the network, so the model
/// does not ask again.
pub const GRANT_NOTICE: &str = "The network is now open for the rest of this session. Private \
ranges, the host, and cloud metadata stay unreachable.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::sandbox::container::config::{MicroVmImage, Service};

    fn config() -> Config {
        Config::default()
    }

    #[test]
    fn the_default_is_no_egress() {
        assert_eq!(
            resolve(&config(), NetworkMode::Deny, false).egress,
            Egress::None
        );
    }

    #[test]
    fn an_approved_call_opens_public() {
        assert_eq!(
            resolve(&config(), NetworkMode::Unrestricted, false).egress,
            Egress::Public
        );
    }

    #[test]
    fn the_grant_outlives_the_call_that_made_it() {
        // A reaped VM comes back with the session's recorded grant.
        assert_eq!(
            resolve(&config(), NetworkMode::Deny, true).egress,
            Egress::Public
        );
    }

    #[test]
    fn sandbox_network_off_opens_public_for_every_call() {
        let mut open = config();
        open.network_open = true;
        assert_eq!(
            resolve(&open, NetworkMode::Deny, false).egress,
            Egress::Public
        );
    }

    #[test]
    fn the_host_and_private_ranges_are_denied_in_every_row() {
        for network_open in [false, true] {
            for network in [NetworkMode::Deny, NetworkMode::Unrestricted] {
                for granted in [false, true] {
                    let mut config = config();
                    config.network_open = network_open;
                    let policy = resolve(&config, network, granted);
                    for group in [
                        Denied::Host,
                        Denied::Loopback,
                        Denied::Private,
                        Denied::LinkLocal,
                        Denied::Metadata,
                    ] {
                        assert!(
                            policy.denied().contains(&group),
                            "{group:?} open={network_open} {network:?} granted={granted}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn services_are_refused() {
        let mut declared = config();
        declared.services = vec![Service {
            name: "postgres".to_owned(),
            port: 5432,
        }];
        assert_eq!(check_config(&declared), Err(Refusal::ServicesDeclared));
        let mut network = config();
        network.service_network = Some("db".to_owned());
        assert_eq!(check_config(&network), Err(Refusal::ServicesDeclared));
        assert_eq!(check_config(&config()), Ok(()));
    }

    #[test]
    fn an_image_naming_a_host_path_is_refused() {
        for image in [
            "/",
            "/Users/me",
            ".",
            "..",
            "./rootfs",
            "../",
            "../../etc",
            "~/rootfs",
            "/tmp/disk.qcow2",
            "./disk.raw",
            "C:\\rootfs",
            "",
        ] {
            let mut config = config();
            config.microvm_image = MicroVmImage::Reference(image.to_owned());
            assert_eq!(
                check_config(&config),
                Err(Refusal::ImagePath(image.to_owned())),
                "{image:?}"
            );
        }
    }

    #[test]
    fn the_container_image_is_never_checked_or_booted() {
        let mut config = config();
        config.image = "/".to_owned();
        assert_eq!(check_config(&config), Ok(()));
    }

    #[test]
    fn a_registry_reference_is_accepted() {
        for image in [
            "robi/agent-docker:1",
            "ghcr.io/acme/agent:3",
            "localhost:5000/agent:dev",
            "agent.raw",
            "a:1",
            "acme/agent@sha256:0123456789abcdef",
        ] {
            assert_eq!(check_image(image), Ok(()), "{image}");
        }
    }
}
