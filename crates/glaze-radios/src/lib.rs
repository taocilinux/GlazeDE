//! NetworkManager, standalone iwd and BlueZ on the system bus.
mod iwd;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use glib::variant::{FromVariant, ObjectPath, ToVariant};
use glib::Variant;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIFI: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_AP: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NM_PROFILE: &str = "org.freedesktop.NetworkManager.Settings.Connection";
const NM_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const BLUEZ: &str = "org.bluez";
const BT_ADAPTER: &str = "org.bluez.Adapter1";
const BT_DEVICE: &str = "org.bluez.Device1";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

type Properties = HashMap<String, Variant>;
type Interfaces = HashMap<String, Properties>;

#[derive(Clone)]
pub struct Service {
    bus: gio::DBusConnection,
    name: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Wifi,
    Bluetooth,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Radio {
    backend: &'static str,
    pub path: ObjectPath,
    pub enabled: bool,
    pub available: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Device {
    pub path: ObjectPath,
    pub name: String,
    pub connected: bool,
    pub detail: String,
    connection: Connection,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum WifiSecurity {
    Open,
    Psk,
    Sae,
    Owe,
    Profile,
}

#[derive(Clone, PartialEq, Eq)]
enum Connection {
    Wifi {
        ssid: Vec<u8>,
        security: WifiSecurity,
        saved: Option<ObjectPath>,
    },
    Bluetooth {
        paired: bool,
    },
}

#[derive(PartialEq, Eq)]
pub struct State {
    pub radio: Option<Radio>,
    pub devices: Vec<Device>,
}

struct ActiveWifi {
    connection: ObjectPath,
    access_point: ObjectPath,
    profile: Option<ObjectPath>,
}

impl Radio {
    pub fn standalone_iwd(&self) -> bool {
        self.backend == iwd::IWD
    }
}

impl Device {
    pub fn action(&self) -> &'static str {
        if self.connected {
            "Disconnect"
        } else if matches!(self.connection, Connection::Bluetooth { paired: false }) {
            "Pair"
        } else {
            "Connect"
        }
    }

    pub fn can_forget(&self) -> bool {
        matches!(
            self.connection,
            Connection::Wifi { saved: Some(_), .. } | Connection::Bluetooth { paired: true }
        )
    }

    pub fn takes_password(&self) -> bool {
        matches!(
            self.connection,
            Connection::Wifi {
                security: WifiSecurity::Psk | WifiSecurity::Sae,
                saved: None,
                ..
            }
        )
    }
}

fn has_adapter(class: &Path) -> bool {
    std::fs::read_dir(class).is_ok_and(|mut adapters| adapters.next().is_some())
}

impl Service {
    pub async fn open(kind: Kind) -> Result<Self, String> {
        let bus = gio::bus_get_future(gio::BusType::System)
            .await
            .map_err(|_| "The system service is unavailable.".to_string())?;
        let name = match kind {
            Kind::Wifi => NM,
            Kind::Bluetooth => BLUEZ,
        };
        let mut service = Self { bus, name };
        if kind == Kind::Wifi {
            service.choose_wifi().await?;
        }
        Ok(service)
    }

    pub fn backend_label(&self) -> &'static str {
        match self.name {
            NM => "NetworkManager",
            iwd::IWD => "iwd",
            _ => "BlueZ",
        }
    }

    fn check_radio(&self, radio: &Radio) -> Result<(), String> {
        if radio.backend != self.name {
            return Err("The Wi-Fi service changed. Please try again.".into());
        }
        Ok(())
    }

    pub fn subscriptions(
        &self,
        changed: impl Fn() + Clone + 'static,
    ) -> [gio::SignalSubscription; 2] {
        let owner_changed = changed.clone();
        let bluetooth = self.name == BLUEZ;
        [
            self.bus.subscribe_to_signal(
                Some(self.name),
                None,
                None,
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    if signal.signal_name == "PropertiesChanged" {
                        if let Some((_, properties, invalidated)) =
                            signal.parameters.get::<(String, Properties, Vec<String>)>()
                        {
                            if invalidated.is_empty()
                                && properties
                                    .keys()
                                    .all(|key| matches!(key.as_str(), "Strength" | "RSSI"))
                            {
                                return;
                            }
                        }
                    }
                    if matches!(
                        signal.signal_name,
                        "PropertiesChanged"
                            | "AccessPointAdded"
                            | "AccessPointRemoved"
                            | "DeviceAdded"
                            | "DeviceRemoved"
                            | "InterfacesAdded"
                            | "InterfacesRemoved"
                            | "NewConnection"
                            | "Updated"
                            | "Removed"
                    ) {
                        changed();
                    }
                },
            ),
            self.bus.subscribe_to_signal(
                Some("org.freedesktop.DBus"),
                Some("org.freedesktop.DBus"),
                Some("NameOwnerChanged"),
                None,
                None,
                gio::DBusSignalFlags::NONE,
                move |signal| {
                    let name = signal.parameters.child_value(0);
                    if matches!(
                        (bluetooth, name.str()),
                        (true, Some(BLUEZ)) | (false, Some(NM | iwd::IWD))
                    ) {
                        owner_changed();
                    }
                },
            ),
        ]
    }

    pub fn bus(&self) -> &gio::DBusConnection {
        &self.bus
    }

    async fn call(
        &self,
        path: &str,
        interface: &str,
        method: &str,
        args: Option<Variant>,
        timeout_ms: i32,
    ) -> Result<Variant, String> {
        self.bus
            .call_future(
                Some(self.name),
                path,
                interface,
                method,
                args.as_ref(),
                None,
                gio::DBusCallFlags::NONE,
                timeout_ms,
            )
            .await
            .map_err(|error| {
                error
                    .message()
                    .splitn(3, ':')
                    .nth(2)
                    .unwrap_or(error.message())
                    .trim()
                    .to_owned()
            })
    }

    async fn properties(&self, path: &str, interface: &str) -> Result<Properties, String> {
        let result = self
            .call(
                path,
                PROPERTIES,
                "GetAll",
                Some((interface,).to_variant()),
                3000,
            )
            .await?;
        reply::<(Properties,)>(&result).map(|(properties,)| properties)
    }

    async fn property<T: FromVariant>(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Result<T, String> {
        let result = self
            .call(
                path,
                PROPERTIES,
                "Get",
                Some((interface, name).to_variant()),
                3000,
            )
            .await?;
        let (value,) = reply::<(Variant,)>(&result)?;
        reply(&value)
    }

    pub async fn set_enabled(&self, radio: &Radio, value: bool) -> Result<(), String> {
        self.check_radio(radio)?;
        let (path, interface, name) = if self.name == NM {
            (NM_PATH, NM, "WirelessEnabled")
        } else if self.name == iwd::IWD {
            (radio.path.as_str(), iwd::DEVICE, "Powered")
        } else {
            (radio.path.as_str(), BT_ADAPTER, "Powered")
        };
        self.call(
            path,
            PROPERTIES,
            "Set",
            Some((interface, name, value.to_variant()).to_variant()),
            6000,
        )
        .await?;
        Ok(())
    }

    /// Read power without fetching access points or saved connection profiles.
    pub async fn power(&self) -> Result<Option<Radio>, String> {
        Ok(self.snapshot(false).await?.radio)
    }

    pub async fn state(&self) -> Result<State, String> {
        self.snapshot(true).await
    }

    async fn snapshot(&self, details: bool) -> Result<State, String> {
        if self.name == NM {
            self.wifi_state(details).await
        } else if self.name == iwd::IWD {
            self.iwd_state(details).await
        } else {
            self.bluetooth_state(details).await
        }
    }

    async fn wifi_state(&self, details: bool) -> Result<State, String> {
        let enabled = self
            .property::<bool>(NM_PATH, NM, "WirelessEnabled")
            .await?;
        let available = self
            .property::<bool>(NM_PATH, NM, "WirelessHardwareEnabled")
            .await?;
        let response = self.call(NM_PATH, NM, "GetDevices", None, 3000).await?;
        let (devices,) = reply::<(Vec<ObjectPath>,)>(&response)?;
        for path in devices {
            let Ok(device) = self.properties(&path, NM_DEVICE).await else {
                continue;
            };
            if get::<u32>(&device, "DeviceType") != Some(2)
                || get::<bool>(&device, "Managed") != Some(true)
            {
                continue;
            }
            let radio = Radio {
                backend: self.name,
                path,
                enabled,
                available,
            };
            let devices = if details && enabled && available {
                self.access_points(&radio.path).await?
            } else {
                Vec::new()
            };
            return Ok(State {
                radio: Some(radio),
                devices,
            });
        }
        Ok(State {
            radio: None,
            devices: Vec::new(),
        })
    }

    async fn active_wifi(&self, device: &str) -> Result<ActiveWifi, String> {
        let connection: ObjectPath = self.property(device, NM_DEVICE, "ActiveConnection").await?;
        let access_point = self.property(device, NM_WIFI, "ActiveAccessPoint").await?;
        let profile = if connection.as_str() == "/" {
            None
        } else {
            self.property::<ObjectPath>(&connection, NM_ACTIVE, "Connection")
                .await
                .ok()
                .filter(|path| path.as_str() != "/")
        };
        let current: ObjectPath = self.property(device, NM_DEVICE, "ActiveConnection").await?;
        if current != connection {
            return Err("The active Wi-Fi network changed. Try again.".into());
        }
        Ok(ActiveWifi {
            connection,
            access_point,
            profile,
        })
    }

    async fn access_points(&self, path: &str) -> Result<Vec<Device>, String> {
        let response = self
            .call(path, NM_WIFI, "GetAccessPoints", None, 3000)
            .await?;
        let (paths,) = reply::<(Vec<ObjectPath>,)>(&response)?;
        let active = self.active_wifi(path).await?;
        let profiles = self.wifi_profiles(path).await?;
        let mut devices = Vec::new();
        for path in paths {
            let Ok(props) = self.properties(&path, NM_AP).await else {
                continue;
            };
            let Some(ssid) = get::<Vec<u8>>(&props, "Ssid").filter(|value| !value.is_empty())
            else {
                continue;
            };
            let flags = get::<u32>(&props, "WpaFlags").unwrap_or(0)
                | get::<u32>(&props, "RsnFlags").unwrap_or(0);
            let privacy = get::<u32>(&props, "Flags").unwrap_or(0) & 1 != 0;
            let security = security(flags, privacy);
            let connected = active.access_point == path;
            let signal = get::<u8>(&props, "Strength").unwrap_or(0);
            let detail = if connected {
                "Connected".into()
            } else {
                let label = if security == WifiSecurity::Open {
                    "Open"
                } else {
                    "Secured"
                };
                format!("{label} · {signal}% signal")
            };
            let saved = profiles
                .get(&(ssid.clone(), security.clone()))
                .or_else(|| {
                    (flags & 0x100 != 0 && flags & 0x400 != 0)
                        .then(|| {
                            profiles.get(&(
                                ssid.clone(),
                                if security == WifiSecurity::Sae {
                                    WifiSecurity::Psk
                                } else {
                                    WifiSecurity::Sae
                                },
                            ))
                        })
                        .flatten()
                })
                .cloned();
            let saved = if connected {
                active.profile.clone()
            } else {
                saved
            };
            devices.push((
                signal,
                Device {
                    path,
                    connected,
                    detail,
                    name: display_name(&String::from_utf8_lossy(&ssid)),
                    connection: Connection::Wifi {
                        ssid,
                        security,
                        saved,
                    },
                },
            ));
        }
        devices.sort_by_key(|(signal, ap)| (!ap.connected, std::cmp::Reverse(*signal)));
        let mut seen = HashSet::new();
        let devices = devices
            .into_iter()
            .filter_map(|(_, ap)| {
                let Connection::Wifi { ssid, security, .. } = &ap.connection else {
                    return None;
                };
                seen.insert((ssid.clone(), security.clone())).then_some(ap)
            })
            .collect();
        Ok(devices)
    }

    async fn wifi_profiles(
        &self,
        path: &str,
    ) -> Result<HashMap<(Vec<u8>, WifiSecurity), ObjectPath>, String> {
        let paths = self
            .property::<Vec<ObjectPath>>(path, NM_DEVICE, "AvailableConnections")
            .await?;
        let mut profiles = HashMap::new();
        for path in paths {
            let Ok(value) = self
                .call(&path, NM_PROFILE, "GetSettings", None, 3000)
                .await
            else {
                continue;
            };
            let Ok((settings,)) = reply::<(Interfaces,)>(&value) else {
                continue;
            };
            let Some(wireless) = settings.get("802-11-wireless") else {
                continue;
            };
            let Some(ssid) = get::<Vec<u8>>(wireless, "ssid") else {
                continue;
            };
            let security = match settings.get("802-11-wireless-security") {
                Some(auth) => match get::<String>(auth, "key-mgmt").as_deref() {
                    Some("wpa-psk") => WifiSecurity::Psk,
                    Some("sae") => WifiSecurity::Sae,
                    Some("owe") => WifiSecurity::Owe,
                    _ => WifiSecurity::Profile,
                },
                None => WifiSecurity::Open,
            };
            profiles.entry((ssid, security)).or_insert(path);
        }
        Ok(profiles)
    }

    async fn bluetooth_state(&self, details: bool) -> Result<State, String> {
        // systemd does not start BlueZ without an adapter, so asking for it
        // would only end in a D-Bus timeout.
        if !has_adapter(Path::new("/sys/class/bluetooth")) {
            return Ok(State {
                radio: None,
                devices: Vec::new(),
            });
        }
        let result = self
            .call(
                "/",
                "org.freedesktop.DBus.ObjectManager",
                "GetManagedObjects",
                None,
                4000,
            )
            .await?;
        let (objects,) = reply::<(HashMap<ObjectPath, Interfaces>,)>(&result)?;
        let radio = objects
            .iter()
            .filter_map(|(path, interfaces)| {
                let props = interfaces.get(BT_ADAPTER)?;
                Some(Radio {
                    backend: self.name,
                    path: path.clone(),
                    enabled: get::<bool>(props, "Powered").unwrap_or(false),
                    available: true,
                })
            })
            .min_by_key(|radio| radio.path.as_str().to_owned());
        let mut devices = Vec::new();
        if let Some(radio) = radio.as_ref().filter(|radio| details && radio.enabled) {
            for (path, interfaces) in objects {
                let Some(props) = interfaces.get(BT_DEVICE) else {
                    continue;
                };
                if get::<ObjectPath>(props, "Adapter").as_ref() != Some(&radio.path) {
                    continue;
                }
                let Some(name) = get::<String>(props, "Alias") else {
                    continue;
                };
                let connected = get::<bool>(props, "Connected").unwrap_or(false);
                let paired = get::<bool>(props, "Paired").unwrap_or(false);
                let detail = match (connected, paired) {
                    (true, _) => "Connected",
                    (false, true) => "Paired",
                    (false, false) => "Not paired",
                };
                devices.push(Device {
                    path,
                    name: display_name(&name),
                    connected,
                    detail: detail.into(),
                    connection: Connection::Bluetooth { paired },
                });
            }
            devices.sort_by_key(|device| (!device.connected, device.name.to_lowercase()));
        }
        Ok(State { radio, devices })
    }

    pub async fn scan(&self, radio: &Radio) -> Result<(), String> {
        self.check_radio(radio)?;
        if self.name == iwd::IWD {
            self.call(&radio.path, iwd::STATION, "Scan", None, 6000)
                .await?;
            return Ok(());
        }
        if self.name == BLUEZ {
            self.call(&radio.path, BT_ADAPTER, "StartDiscovery", None, 5000)
                .await?;
            glib::timeout_future(Duration::from_secs(6)).await;
            self.call(&radio.path, BT_ADAPTER, "StopDiscovery", None, 5000)
                .await?;
            return Ok(());
        }
        let previous = self
            .property::<i64>(&radio.path, NM_WIFI, "LastScan")
            .await?;
        self.call(
            &radio.path,
            NM_WIFI,
            "RequestScan",
            Some((Properties::new(),).to_variant()),
            4000,
        )
        .await?;
        for _ in 0..16 {
            glib::timeout_future(Duration::from_millis(250)).await;
            if self
                .property::<i64>(&radio.path, NM_WIFI, "LastScan")
                .await?
                != previous
            {
                break;
            }
        }
        Ok(())
    }

    pub async fn cancel_pairing(&self, path: &ObjectPath) -> Result<(), String> {
        self.call(path, BT_DEVICE, "CancelPairing", None, 5000)
            .await
            .map(|_| ())
    }

    pub async fn forget(&self, radio: &Radio, device: &Device) -> Result<(), String> {
        self.check_radio(radio)?;
        match &device.connection {
            Connection::Wifi {
                saved: Some(profile),
                ..
            } => {
                if self.name == iwd::IWD {
                    return self.iwd_forget(device, profile).await;
                }
                if device.connected {
                    let active = self.active_wifi(&radio.path).await?;
                    if active.access_point != device.path
                        || active.profile.as_ref() != Some(profile)
                    {
                        return Err("The active Wi-Fi network changed. Try again.".into());
                    }
                }
                self.call(profile, NM_PROFILE, "Delete", None, 6000)
                    .await
                    .map(|_| ())
            }
            Connection::Bluetooth { paired: true } => self
                .call(
                    &radio.path,
                    BT_ADAPTER,
                    "RemoveDevice",
                    Some((device.path.clone(),).to_variant()),
                    6000,
                )
                .await
                .map(|_| ()),
            _ => Err("This device has no saved settings.".into()),
        }
    }

    pub async fn connect(
        &self,
        radio: &Radio,
        device: &Device,
        password: Option<&str>,
    ) -> Result<(), String> {
        self.check_radio(radio)?;
        match &device.connection {
            Connection::Bluetooth { paired } => {
                let method = if device.connected {
                    "Disconnect"
                } else if *paired {
                    "Connect"
                } else {
                    "Pair"
                };
                self.call(
                    &device.path,
                    BT_DEVICE,
                    method,
                    None,
                    if method == "Pair" { 125_000 } else { 30_000 },
                )
                .await?;
            }
            Connection::Wifi {
                ssid,
                security,
                saved,
            } => {
                if self.name == iwd::IWD {
                    return self.iwd_connect(radio, device, password).await;
                }
                if device.connected {
                    let active = self.active_wifi(&radio.path).await?;
                    if active.access_point != device.path || active.connection.as_str() == "/" {
                        return Err("The active Wi-Fi network changed. Try again.".into());
                    }
                    self.call(
                        NM_PATH,
                        NM,
                        "DeactivateConnection",
                        Some((active.connection,).to_variant()),
                        10000,
                    )
                    .await?;
                    return Ok(());
                }
                let active = if let Some(profile) = saved {
                    let args =
                        (profile.clone(), radio.path.clone(), device.path.clone()).to_variant();
                    let response = self
                        .call(NM_PATH, NM, "ActivateConnection", Some(args), 8000)
                        .await?;
                    reply::<(ObjectPath,)>(&response)?.0
                } else if password.is_some()
                    || matches!(security, WifiSecurity::Open | WifiSecurity::Owe)
                {
                    self.add_wifi(radio, device, ssid, security, password)
                        .await?
                } else {
                    return Err("Set up a connection profile for this network first.".into());
                };
                for _ in 0..64 {
                    match self.property::<u32>(&active, NM_ACTIVE, "State").await {
                        Ok(2) => return Ok(()),
                        Ok(1) => glib::timeout_future(Duration::from_millis(400)).await,
                        _ => {
                            return Err("Could not connect. Check the network and try again.".into())
                        }
                    }
                }
                return Err("The network is taking too long to connect.".into());
            }
        }
        Ok(())
    }

    async fn add_wifi(
        &self,
        radio: &Radio,
        device: &Device,
        ssid: &[u8],
        security: &WifiSecurity,
        password: Option<&str>,
    ) -> Result<ObjectPath, String> {
        let mut settings = HashMap::<&str, Properties>::new();
        let permission = format!("user:{}:", glib::user_name().to_string_lossy());
        settings.insert(
            "connection",
            Properties::from([
                ("id".into(), device.name.to_variant()),
                ("type".into(), "802-11-wireless".to_variant()),
                ("permissions".into(), vec![permission].to_variant()),
            ]),
        );
        settings.insert(
            "802-11-wireless",
            HashMap::from([("ssid".into(), ssid.to_variant())]),
        );
        let key = match security {
            WifiSecurity::Psk => Some("wpa-psk"),
            WifiSecurity::Sae => Some("sae"),
            WifiSecurity::Owe => Some("owe"),
            _ => None,
        };
        if let Some(key) = key {
            let mut auth = HashMap::from([("key-mgmt".into(), key.to_variant())]);
            if let Some(password) = password {
                auth.insert("psk".into(), password.to_variant());
            }
            settings.insert("802-11-wireless-security", auth);
        }
        let args = (settings, radio.path.clone(), device.path.clone()).to_variant();
        let result = self
            .call(NM_PATH, NM, "AddAndActivateConnection", Some(args), 8000)
            .await?;
        let (_, active) = reply::<(ObjectPath, ObjectPath)>(&result)?;
        Ok(active)
    }
}

fn get<T: FromVariant>(properties: &Properties, key: &str) -> Option<T> {
    properties.get(key)?.get()
}

fn reply<T: FromVariant>(value: &Variant) -> Result<T, String> {
    value
        .get()
        .ok_or_else(|| "The system service returned an unexpected response.".into())
}

fn display_name(name: &str) -> String {
    name.chars()
        .map(|character| {
            if character.is_control() {
                '�'
            } else {
                character
            }
        })
        .collect()
}

fn security(flags: u32, privacy: bool) -> WifiSecurity {
    const PSK: u32 = 0x100;
    const SAE: u32 = 0x400;
    const OWE: u32 = 0x800;
    if flags & SAE != 0 {
        WifiSecurity::Sae
    } else if flags & PSK != 0 {
        WifiSecurity::Psk
    } else if flags & OWE != 0 {
        WifiSecurity::Owe
    } else if privacy || flags != 0 {
        WifiSecurity::Profile
    } else {
        WifiSecurity::Open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_personal_wifi_without_treating_enterprise_as_open() {
        assert!(matches!(security(0, false), WifiSecurity::Open));
        assert!(matches!(security(0x200, true), WifiSecurity::Profile));
        assert!(matches!(security(0x100 | 0x400, true), WifiSecurity::Sae));
        assert!(matches!(security(0x400, true), WifiSecurity::Sae));
    }
}
