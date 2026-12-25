use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use mdns_sd::{ServiceDaemon, ServiceInfo};
use url::Url;
use vibex_core::{
    RemoteLanPairingAdvertisement, RemoteZeroConfigLanPairingAdvertisement, VibexError, VibexResult,
};

pub const LAN_PAIRING_SERVICE_TYPE: &str = "_vibex._tcp.local.";

/// One peer Vibex instance discovered on the local network via mDNS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanDiscoveredColleague {
    pub advertisement_id: String,
    pub display_name: String,
    pub server_id: Option<String>,
    pub server_identity_public_key: Option<String>,
    pub direct_origin: Option<String>,
    pub port: u16,
    pub zero_config: bool,
}

/// Runs a bounded, non-panicking mDNS browse on `_vibex._tcp.local.` to locate
/// nearby colleagues advertising pairing availability on the office LAN.
pub fn discover_lan_colleagues(
    timeout: std::time::Duration,
    exclude_server_id: Option<&str>,
) -> Vec<LanDiscoveredColleague> {
    use std::collections::BTreeMap;
    use std::time::Instant;

    let Ok(daemon) = ServiceDaemon::new() else {
        return Vec::new();
    };
    let Ok(receiver) = daemon.browse(LAN_PAIRING_SERVICE_TYPE) else {
        let _ = daemon.shutdown();
        return Vec::new();
    };
    let deadline = Instant::now()
        + timeout.clamp(
            std::time::Duration::from_millis(150),
            std::time::Duration::from_secs(3),
        );
    let mut found: BTreeMap<String, LanDiscoveredColleague> = BTreeMap::new();
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        match receiver.recv_timeout(remaining) {
            Ok(mdns_sd::ServiceEvent::ServiceResolved(info)) => {
                let props = info.get_properties();
                let pairing = props.get_property_val_str("pairing").unwrap_or_default();
                if pairing != "available" {
                    continue;
                }
                let server_id = props
                    .get_property_val_str("server_id")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                if let (Some(excl), Some(sid)) = (exclude_server_id, server_id.as_deref())
                    && excl == sid
                {
                    continue;
                }
                let advertisement_id = props
                    .get_property_val_str("advertisement_id")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| info.get_fullname().to_string());
                let display_name = props
                    .get_property_val_str("display_name")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| info.get_hostname().trim_end_matches('.').to_string());
                let port = info.get_port();
                let zero_config = props.get_property_val_str("mode") == Some("zero_config");
                let server_identity_public_key = props
                    .get_property_val_str("server_identity_public_key")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned);
                let scheme = if zero_config { "http" } else { "https" };
                let direct_origin = info
                    .get_addresses_v4()
                    .into_iter()
                    .next()
                    .map(|ip| format!("{scheme}://{ip}:{port}"));
                let dedup_key = server_id
                    .clone()
                    .unwrap_or_else(|| advertisement_id.clone());
                found.insert(
                    dedup_key,
                    LanDiscoveredColleague {
                        advertisement_id,
                        display_name,
                        server_id,
                        server_identity_public_key,
                        direct_origin,
                        port,
                        zero_config,
                    },
                );
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let _ = daemon.stop_browse(LAN_PAIRING_SERVICE_TYPE);
    let _ = daemon.shutdown();
    found.into_values().collect()
}

pub trait LanPairingAdvertiser: Send + Sync {
    fn start(&self, advertisement: &RemoteLanPairingAdvertisement) -> VibexResult<()>;
    fn stop(&self) -> VibexResult<()>;
}

pub trait ZeroConfigLanPairingAdvertiser: Send + Sync {
    fn start(&self, advertisement: &RemoteZeroConfigLanPairingAdvertisement) -> VibexResult<()>;
    fn stop(&self) -> VibexResult<()>;
}

#[derive(Default)]
pub struct MdnsLanPairingAdvertiser {
    registered: Mutex<Option<RegisteredService>>,
}

#[derive(Default)]
pub struct MdnsZeroConfigLanPairingAdvertiser {
    registered: Mutex<Option<RegisteredService>>,
}

impl std::fmt::Debug for MdnsZeroConfigLanPairingAdvertiser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MdnsZeroConfigLanPairingAdvertiser")
            .field(
                "advertising",
                &self
                    .registered
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .is_some(),
            )
            .finish()
    }
}

impl std::fmt::Debug for MdnsLanPairingAdvertiser {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MdnsLanPairingAdvertiser")
            .field(
                "advertising",
                &self
                    .registered
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .is_some(),
            )
            .finish()
    }
}

struct RegisteredService {
    daemon: ServiceDaemon,
    fullname: String,
}

impl LanPairingAdvertiser for MdnsLanPairingAdvertiser {
    fn start(&self, advertisement: &RemoteLanPairingAdvertisement) -> VibexResult<()> {
        validate_advertisement(advertisement)?;
        self.stop()?;

        let origin =
            Url::parse(&advertisement.direct_origin).map_err(|_| invalid_advertisement())?;
        let host = origin.host_str().ok_or_else(invalid_advertisement)?;
        let port = origin
            .port_or_known_default()
            .ok_or_else(invalid_advertisement)?;
        let properties = vec![
            ("version", "1".to_string()),
            ("advertisement_id", advertisement.advertisement_id.clone()),
            ("display_name", advertisement.display_name.clone()),
            ("protocol_min", advertisement.protocol_min.to_string()),
            ("protocol_max", advertisement.protocol_max.to_string()),
            ("pairing", "available".to_string()),
        ];
        let service = ServiceInfo::new(
            LAN_PAIRING_SERVICE_TYPE,
            &advertisement.service_instance,
            host,
            "",
            port,
            properties.as_slice(),
        )
        .map_err(|_| invalid_advertisement())?
        .enable_addr_auto();
        let fullname = service.get_fullname().to_string();
        let daemon = ServiceDaemon::new().map_err(|_| {
            VibexError::process(
                "remote_lan_advertiser_unavailable",
                "the LAN pairing advertiser could not start",
            )
        })?;
        if daemon.register(service).is_err() {
            let _ = daemon.shutdown();
            return Err(VibexError::process(
                "remote_lan_advertisement_failed",
                "the LAN pairing service could not be advertised",
            ));
        }
        let mut registered = self
            .registered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *registered = Some(RegisteredService { daemon, fullname });
        Ok(())
    }

    fn stop(&self) -> VibexResult<()> {
        stop_registered(&self.registered)
    }
}

impl ZeroConfigLanPairingAdvertiser for MdnsZeroConfigLanPairingAdvertiser {
    fn start(&self, advertisement: &RemoteZeroConfigLanPairingAdvertisement) -> VibexResult<()> {
        validate_zero_config_advertisement(advertisement)?;
        self.stop()?;

        let properties = vec![
            ("version", "1".to_string()),
            ("mode", "zero_config".to_string()),
            ("advertisement_id", advertisement.advertisement_id.clone()),
            ("display_name", advertisement.display_name.clone()),
            ("server_id", advertisement.server_id.clone()),
            (
                "server_identity_public_key",
                advertisement.server_identity_public_key.clone(),
            ),
            ("protocol_min", advertisement.protocol_min.to_string()),
            ("protocol_max", advertisement.protocol_max.to_string()),
            ("pairing", "available".to_string()),
        ];
        let host_suffix = advertisement
            .advertisement_id
            .rsplit_once('-')
            .map_or(advertisement.advertisement_id.as_str(), |(_, suffix)| {
                suffix
            })
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .take(12)
            .collect::<String>();
        let host = format!("vibex-{host_suffix}.local.");
        let service = ServiceInfo::new(
            LAN_PAIRING_SERVICE_TYPE,
            &advertisement.service_instance,
            &host,
            "",
            advertisement.local_port,
            properties.as_slice(),
        )
        .map_err(|_| invalid_advertisement())?
        .enable_addr_auto();
        let fullname = service.get_fullname().to_string();
        let daemon = ServiceDaemon::new().map_err(|_| {
            VibexError::process(
                "remote_zero_config_advertiser_unavailable",
                "zero-config LAN pairing advertiser could not start",
            )
        })?;
        if daemon.register(service).is_err() {
            let _ = daemon.shutdown();
            return Err(VibexError::process(
                "remote_zero_config_advertisement_failed",
                "zero-config LAN pairing service could not be advertised",
            ));
        }
        let mut registered = self
            .registered
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *registered = Some(RegisteredService { daemon, fullname });
        Ok(())
    }

    fn stop(&self) -> VibexResult<()> {
        stop_registered(&self.registered)
    }
}

fn validate_advertisement(advertisement: &RemoteLanPairingAdvertisement) -> VibexResult<()> {
    let txt_bytes = advertisement.advertisement_id.len()
        + advertisement.display_name.len()
        + advertisement.protocol_min.to_string().len()
        + advertisement.protocol_max.to_string().len()
        + 96;
    if advertisement.service_instance.is_empty()
        || advertisement.service_instance.len() > 63
        || advertisement.display_name.is_empty()
        || advertisement.display_name.len() > 192
        || advertisement.advertisement_id.len() < 16
        || advertisement.advertisement_id.len() > 128
        || advertisement.protocol_min != 2
        || advertisement.protocol_max != 2
        || txt_bytes > 512
    {
        return Err(invalid_advertisement());
    }
    let url = Url::parse(&advertisement.direct_origin).map_err(|_| invalid_advertisement())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return Err(invalid_advertisement());
    }
    Ok(())
}

fn validate_zero_config_advertisement(
    advertisement: &RemoteZeroConfigLanPairingAdvertisement,
) -> VibexResult<()> {
    let public_key_valid = URL_SAFE_NO_PAD
        .decode(&advertisement.server_identity_public_key)
        .ok()
        .is_some_and(|key| key.len() == 32 && key.iter().any(|byte| *byte != 0));
    let txt_bytes = advertisement.advertisement_id.len()
        + advertisement.display_name.len()
        + advertisement.server_id.len()
        + advertisement.server_identity_public_key.len()
        + 160;
    if advertisement.service_instance.is_empty()
        || advertisement.service_instance.len() > 63
        || advertisement.display_name.is_empty()
        || advertisement.display_name.len() > 192
        || advertisement.advertisement_id.len() < 16
        || advertisement.advertisement_id.len() > 128
        || advertisement.server_id.is_empty()
        || advertisement.server_id.len() > 128
        || !public_key_valid
        || advertisement.local_port == 0
        || advertisement.protocol_min != 2
        || advertisement.protocol_max != 2
        || txt_bytes > 512
    {
        return Err(invalid_advertisement());
    }
    Ok(())
}

fn stop_registered(registered: &Mutex<Option<RegisteredService>>) -> VibexResult<()> {
    let registered = registered
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    if let Some(registered) = registered {
        let _ = registered.daemon.unregister(&registered.fullname);
        let _ = registered.daemon.shutdown();
    }
    Ok(())
}

fn invalid_advertisement() -> VibexError {
    VibexError::validation(
        "remote_lan_advertisement_invalid",
        "LAN pairing advertisement is invalid or exceeds its bounds",
    )
}

impl Drop for MdnsLanPairingAdvertiser {
    fn drop(&mut self) {
        if let Some(registered) = self
            .registered
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            let _ = registered.daemon.unregister(&registered.fullname);
            let _ = registered.daemon.shutdown();
        }
    }
}

impl Drop for MdnsZeroConfigLanPairingAdvertiser {
    fn drop(&mut self) {
        if let Some(registered) = self
            .registered
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            let _ = registered.daemon.unregister(&registered.fullname);
            let _ = registered.daemon.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advertisement_validation_rejects_oversized_metadata() {
        let advertisement = RemoteLanPairingAdvertisement {
            advertisement_id: "adv-01234567890123456789".into(),
            service_instance: "Vibex Desktop-01234567".into(),
            display_name: "x".repeat(400),
            direct_origin: "https://desktop.example.test".into(),
            protocol_min: 2,
            protocol_max: 2,
        };
        assert_eq!(
            validate_advertisement(&advertisement).unwrap_err().code,
            "remote_lan_advertisement_invalid"
        );
    }

    #[test]
    fn zero_config_advertisement_requires_a_valid_desktop_identity() {
        let mut advertisement = RemoteZeroConfigLanPairingAdvertisement {
            advertisement_id: "local-adv-0123456789012345".into(),
            service_instance: "Vibex Desktop-01234567".into(),
            display_name: "Vibex Desktop".into(),
            server_id: "desktop-test".into(),
            server_identity_public_key: URL_SAFE_NO_PAD.encode([7u8; 32]),
            local_port: 4242,
            protocol_min: 2,
            protocol_max: 2,
        };
        validate_zero_config_advertisement(&advertisement).unwrap();

        advertisement.server_identity_public_key = URL_SAFE_NO_PAD.encode([0u8; 32]);
        assert_eq!(
            validate_zero_config_advertisement(&advertisement)
                .unwrap_err()
                .code,
            "remote_lan_advertisement_invalid"
        );
    }

    #[test]
    fn mdns_advertisers_recover_from_poisoned_registered_mutex() {
        use std::sync::Arc;

        let advertiser = Arc::new(MdnsLanPairingAdvertiser::default());
        let _ = std::thread::spawn({
            let advertiser = Arc::clone(&advertiser);
            move || {
                let _guard = advertiser.registered.lock().unwrap();
                panic!("intentional lan advertiser poison");
            }
        })
        .join();
        assert!(advertiser.registered.is_poisoned());
        advertiser
            .stop()
            .expect("MdnsLanPairingAdvertiser::stop must recover from poisoned mutex");
        assert!(format!("{advertiser:?}").contains("advertising: false"));

        let zero_config = Arc::new(MdnsZeroConfigLanPairingAdvertiser::default());
        let _ = std::thread::spawn({
            let zero_config = Arc::clone(&zero_config);
            move || {
                let _guard = zero_config.registered.lock().unwrap();
                panic!("intentional zero-config advertiser poison");
            }
        })
        .join();
        assert!(zero_config.registered.is_poisoned());
        zero_config
            .stop()
            .expect("MdnsZeroConfigLanPairingAdvertiser::stop must recover from poisoned mutex");
        assert!(format!("{zero_config:?}").contains("advertising: false"));
    }
}
