//! Standalone iwd. Leave NetworkManager in charge whenever it manages Wi-Fi,
//! including when NetworkManager itself delegates association to iwd.
use super::*;

pub(super) const IWD: &str = "net.connman.iwd";
pub(super) const DEVICE: &str = "net.connman.iwd.Device";
pub(super) const STATION: &str = "net.connman.iwd.Station";
const NETWORK: &str = "net.connman.iwd.Network";
const KNOWN: &str = "net.connman.iwd.KnownNetwork";
const MANAGER: &str = "net.connman.iwd.AgentManager";
const AGENT_PATH: &str = "/org/glaze/Settings/WifiAgent";
const XML: &str = r#"<node><interface name="net.connman.iwd.Agent">
 <method name="RequestPassphrase"><arg type="o" direction="in"/><arg type="s" direction="out"/></method>
 <method name="Cancel"><arg type="s" direction="in"/></method>
 <method name="Release"/>
</interface></node>"#;

async fn owner(bus: &gio::DBusConnection, name: &str) -> Option<String> {
    bus.call_future(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "GetNameOwner",
        Some(&(name,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        3000,
    )
    .await
    .ok()?
    .get::<(String,)>()
    .map(|x| x.0)
}

fn network(path: ObjectPath, props: &Properties, strength: i16) -> Option<Device> {
    let name = get::<String>(props, "Name")?;
    let security = match get::<String>(props, "Type").as_deref() {
        Some("open") => WifiSecurity::Open,
        Some("psk") => WifiSecurity::Psk,
        _ => WifiSecurity::Profile,
    };
    let connected = get::<bool>(props, "Connected").unwrap_or(false);
    let kind = if security == WifiSecurity::Open {
        "Open"
    } else {
        "Secured"
    };
    Some(Device {
        path,
        connected,
        name: display_name(&name),
        detail: if connected {
            "Connected".into()
        } else {
            format!("{kind} · {} dBm", strength / 100)
        },
        connection: Connection::Wifi {
            ssid: name.into_bytes(),
            security,
            saved: get(props, "KnownNetwork"),
        },
    })
}

impl Service {
    pub(super) async fn choose_wifi(&mut self) -> Result<(), String> {
        if owner(&self.bus, IWD).await.is_none() {
            return Ok(());
        }
        if owner(&self.bus, NM).await.is_some() {
            let response = self.call(NM_PATH, NM, "GetDevices", None, 3000).await?;
            for path in reply::<(Vec<ObjectPath>,)>(&response)?.0 {
                let props = self.properties(&path, NM_DEVICE).await?;
                if get::<u32>(&props, "DeviceType") == Some(2)
                    && get::<bool>(&props, "Managed") == Some(true)
                {
                    return Ok(());
                }
            }
        }
        self.name = IWD;
        Ok(())
    }

    pub(super) async fn iwd_state(&self, details: bool) -> Result<State, String> {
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
        let selected = objects
            .iter()
            .filter(|(_, ifaces)| {
                ifaces.contains_key(DEVICE)
                    && (ifaces.contains_key(STATION)
                        || get::<String>(&ifaces[DEVICE], "Mode").as_deref() == Some("station")
                        || (!ifaces[DEVICE].contains_key("Mode")
                            && get::<bool>(&ifaces[DEVICE], "Powered") == Some(false)))
            })
            .min_by_key(|(path, ifaces)| (!ifaces.contains_key(STATION), path.as_str().to_owned()));
        let Some((path, ifaces)) = selected else {
            return Ok(State {
                radio: None,
                devices: vec![],
            });
        };
        let enabled = get::<bool>(&ifaces[DEVICE], "Powered").unwrap_or(false);
        let radio = Radio {
            backend: self.name,
            path: path.clone(),
            enabled,
            available: true,
        };
        let mut devices = vec![];
        if details && enabled && ifaces.contains_key(STATION) {
            let ordered = self
                .call(path, STATION, "GetOrderedNetworks", None, 4000)
                .await?;
            for (path, strength) in reply::<(Vec<(ObjectPath, i16)>,)>(&ordered)?.0 {
                if let Some(props) = objects.get(&path).and_then(|i| i.get(NETWORK)) {
                    if let Some(device) = network(path, props, strength) {
                        devices.push(device);
                    }
                }
            }
            devices.sort_by_key(|d| !d.connected);
        }
        Ok(State {
            radio: Some(radio),
            devices,
        })
    }

    pub(super) async fn iwd_forget(
        &self,
        device: &Device,
        profile: &ObjectPath,
    ) -> Result<(), String> {
        if self
            .property::<ObjectPath>(&device.path, NETWORK, "KnownNetwork")
            .await?
            != *profile
        {
            return Err("The saved network changed. Refresh and try again.".into());
        }
        self.call(profile, KNOWN, "Forget", None, 6000)
            .await
            .map(|_| ())
    }

    pub(super) async fn iwd_connect(
        &self,
        radio: &Radio,
        device: &Device,
        password: Option<&str>,
    ) -> Result<(), String> {
        if device.connected {
            if self
                .property::<ObjectPath>(&radio.path, STATION, "ConnectedNetwork")
                .await?
                != device.path
            {
                return Err("The active Wi-Fi network changed. Try again.".into());
            }
            return self
                .call(&radio.path, STATION, "Disconnect", None, 10000)
                .await
                .map(|_| ());
        }
        let connect = || self.call(&device.path, NETWORK, "Connect", None, 45000);
        let Some(password) = password else {
            if matches!(
                device.connection,
                Connection::Wifi {
                    security: WifiSecurity::Profile,
                    saved: None,
                    ..
                }
            ) {
                return Err("Set up an iwd profile for this network first.".into());
            }
            return connect().await.map(|_| ());
        };
        // Bind the transient agent to the daemon's unique owner and the
        // selected network. Never pass a passphrase through argv or logging.
        let daemon = owner(&self.bus, IWD).await.ok_or("iwd is unavailable.")?;
        let selected = device.path.clone();
        let pass = std::cell::RefCell::new(Some(password.to_owned()));
        let info = gio::DBusNodeInfo::for_xml(XML).map_err(|e| e.to_string())?;
        let iface = info
            .lookup_interface("net.connman.iwd.Agent")
            .ok_or("Missing iwd interface")?;
        let id = self
            .bus
            .register_object(AGENT_PATH, &iface)
            .method_call(move |_, sender, _, _, method, args, call| {
                if sender == Some(daemon.as_str()) {
                    if matches!(method, "Cancel" | "Release") {
                        pass.take();
                        call.return_value(None);
                        return;
                    }
                    if method == "RequestPassphrase"
                        && args
                            .get::<(ObjectPath,)>()
                            .is_some_and(|(path,)| path == selected)
                    {
                        if let Some(secret) = pass.take() {
                            call.return_value(Some(&(secret,).to_variant()));
                            return;
                        }
                    }
                }
                call.return_dbus_error(
                    "net.connman.iwd.Agent.Error.Canceled",
                    "Unexpected network request",
                );
            })
            .build()
            .map_err(|e| e.to_string())?;
        let register = |method| {
            self.call(
                "/net/connman/iwd",
                MANAGER,
                method,
                Some((ObjectPath::try_from(AGENT_PATH).unwrap(),).to_variant()),
                4000,
            )
        };
        let result = match register("RegisterAgent").await {
            Ok(_) => {
                let result = connect().await;
                let _ = register("UnregisterAgent").await;
                result
            }
            Err(e) => Err(e),
        };
        let _ = self.bus.unregister_object(id);
        result.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_personal_saved_and_enterprise() {
        let mut props = Properties::from([("Name".into(), "Test Wi-Fi".to_variant())]);
        let path = ObjectPath::try_from("/network").unwrap();
        for (kind, ask) in [("open", false), ("8021x", false), ("psk", true)] {
            props.insert("Type".into(), kind.to_variant());
            let ap = network(path.clone(), &props, -6500).unwrap();
            assert_eq!(ap.takes_password(), ask);
            assert!(ap.detail.contains("-65 dBm"));
        }
        props.insert("KnownNetwork".into(), path.to_variant());
        let ap = network(path, &props, -6500).unwrap();
        assert!(!ap.takes_password() && ap.can_forget());
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires dbus-daemon and Python GObject bindings"]
fn standalone_iwd_round_trip() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut daemon = Child(
        Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let address = BufReader::new(daemon.0.stdout.take().unwrap())
        .lines()
        .next()
        .unwrap()
        .unwrap();
    let mut mock = Child(
        Command::new("python3")
            .arg("tests/iwd_mock.py")
            .env("DBUS_SESSION_BUS_ADDRESS", &address)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    assert_eq!(
        BufReader::new(mock.0.stdout.take().unwrap())
            .lines()
            .next()
            .unwrap()
            .unwrap(),
        "ready"
    );
    let ctx = glib::MainContext::new();
    ctx.block_on(async {
        let flags = gio::DBusConnectionFlags::AUTHENTICATION_CLIENT
            | gio::DBusConnectionFlags::MESSAGE_BUS_CONNECTION;
        let bus = gio::DBusConnection::for_address_future(&address, flags, None)
            .await
            .unwrap();
        let mut service = Service { bus, name: NM };
        service.choose_wifi().await.unwrap();
        assert_eq!(service.name, IWD);
        let radio = service.power().await.unwrap().unwrap();
        service.set_enabled(&radio, false).await.unwrap();
        assert!(!service.state().await.unwrap().radio.unwrap().enabled);
        service.set_enabled(&radio, true).await.unwrap();
        service.scan(&radio).await.unwrap();
        let current = || async { service.state().await.unwrap().devices.remove(0) };
        let device = current().await;
        assert!(device.takes_password());
        service
            .connect(&radio, &device, Some("fixture-password"))
            .await
            .unwrap();
        let connected = current().await;
        assert!(connected.connected && connected.can_forget());
        service.connect(&radio, &connected, None).await.unwrap();
        let disconnected = current().await;
        assert!(!disconnected.connected);
        service.forget(&radio, &disconnected).await.unwrap();
        assert!(!current().await.can_forget());
        let mut managed = Service {
            bus: service.bus.clone(),
            name: NM,
        };
        managed
            .call(NM_PATH, NM, "Manage", None, 3000)
            .await
            .unwrap();
        managed.choose_wifi().await.unwrap();
        assert_eq!(managed.name, NM);
        assert!(managed.check_radio(&radio).is_err());
    });
}
