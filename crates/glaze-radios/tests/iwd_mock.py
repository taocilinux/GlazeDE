"""Private D-Bus iwd fixture, launched by the Rust integration test."""
from gi.repository import Gio, GLib

bus = Gio.bus_get_sync(Gio.BusType.SESSION)
manager = "/net/connman/iwd"
station = manager + "/0/1"
network = station + "/test_psk"
known = manager + "/known"
iwd = "net.connman.iwd."
variant = GLib.Variant
state = {"powered": True, "connected": False, "saved": False}
agent = None
nm = "org.freedesktop.NetworkManager"
nm_path = "/org/freedesktop/NetworkManager"
nm_device = nm_path + "/Devices/1"

def register(path, interface, methods):
    xml = f'<node><interface name="{interface}">'
    for method, signature in methods.items():
        xml += f'<method name="{method}">'
        for direction, types in zip(("in", "out"), signature):
            for arg in types:
                xml += f'<arg direction="{direction}" type="{arg}"/>'
        xml += '</method>'
    node = Gio.DBusNodeInfo.new_for_xml(xml + "</interface></node>")
    bus.register_object(path, node.interfaces[0], handle, None, None)

def handle(conn, sender, path, interface, method, args, call):
    global agent
    ap = {"Name":variant("s","Test Wi-Fi"), "Type":variant("s","psk"),
          "Connected":variant("b",state["connected"])}
    if state["saved"]:
        ap["KnownNetwork"] = variant("o",known)
    if method == "GetDevices":
        return call.return_value(variant("(ao)", ([nm_device],)))
    if method == "GetAll":
        props = {"DeviceType": variant("u", 2), "Managed": variant("b", state.get("managed", False))}
        return call.return_value(variant("(a{sv})", (props,)))
    if method == "Manage":
        state["managed"] = True
    if method == "GetManagedObjects":
        objects = {station:{iwd+"Device":{"Powered":variant("b",state["powered"])},
                            iwd+"Station":{}}, network:{iwd+"Network":ap}}
        if not state["powered"]:
            del objects[station][iwd+"Station"]
        return call.return_value(variant("(a{oa{sa{sv}}})",(objects,)))
    if method == "GetOrderedNetworks":
        return call.return_value(variant("(a(on))", ([(network,-6200)],)))
    if method == "Get":
        value = variant("o",network) if args[1]=="ConnectedNetwork" else ap[args[1]]
        return call.return_value(variant("(v)",(value,)))
    if method == "Set":
        state["powered"] = args.unpack()[2]
    if method == "RegisterAgent":
        agent = (sender,args[0])
    if method == "UnregisterAgent":
        agent = None
    if method == "Connect":
        def finish(conn, result):
            try:
                assert conn.call_finish(result).unpack() == ("fixture-password",)
                state.update(connected=True,saved=True)
                call.return_value(None)
            except Exception:
                call.return_dbus_error("net.connman.iwd.Error.Failed", "agent failed")
        conn.call(*agent,iwd+"Agent","RequestPassphrase",variant("(o)",(network,)),
                  None,Gio.DBusCallFlags.NONE,3000,None,finish)
        return
    if method == "Disconnect":
        state["connected"]=False
    if method == "Forget":
        state["saved"]=False
    call.return_value(None)

register("/", "org.freedesktop.DBus.ObjectManager", {"GetManagedObjects":([],["a{oa{sa{sv}}}"])})
register(station,iwd+"Station", {"GetOrderedNetworks":([],["a(on)"]), "Scan":([],[]), "Disconnect":([],[])})
register(network,iwd+"Network", {"Connect":([],[])})
register(known,iwd+"KnownNetwork", {"Forget":([],[])})
register(manager,iwd+"AgentManager", {"RegisterAgent":(["o"],[]),"UnregisterAgent":(["o"],[])})
for path in (network,station):
    register(path,"org.freedesktop.DBus.Properties", {"Get":(["s","s"],["v"]),"Set":(["s","s","v"],[])})
bus.call_sync("org.freedesktop.DBus","/org/freedesktop/DBus","org.freedesktop.DBus","RequestName",
              variant("(su)",("net.connman.iwd",0)),None,Gio.DBusCallFlags.NONE,3000,None)
register(nm_path, nm, {"GetDevices":([],["ao"]), "Manage":([],[])})
register(nm_device, "org.freedesktop.DBus.Properties", {"GetAll":(["s"],["a{sv}"])})
bus.call_sync("org.freedesktop.DBus","/org/freedesktop/DBus","org.freedesktop.DBus","RequestName",
              variant("(su)",(nm,0)),None,Gio.DBusCallFlags.NONE,3000,None)
print("ready",flush=True)
GLib.MainLoop().run()
