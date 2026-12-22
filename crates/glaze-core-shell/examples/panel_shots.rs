//! Render each flyout and an app menu to PNG files, to look at them without a session.
//! Usage: cargo run -p glaze-core-shell --example panel_shots -- OUT_DIR
use glaze_core_shell::status::{Link, Status};
use glaze_core_shell::{draw, CoreShell, PointerButton};

fn main() {
    let out = std::path::PathBuf::from(std::env::args().nth(1).expect("OUT_DIR"));
    let apps = [
        ("org.taoci.Files", "Files"),
        ("firefox", "Firefox"),
        ("org.taoci.Terminal", "Terminal"),
    ];
    let apps = apps
        .map(|(id, name)| {
            serde_json::from_value(serde_json::json!({
                "id": id, "name": name, "exec": id, "source_path": ""
            }))
            .unwrap()
        })
        .to_vec();
    let mut s = CoreShell::with_apps(Default::default(), None, apps);
    let (w, h) = (1280, 800);
    s.set_size(w, h);
    s.set_windows(vec![serde_json::from_value(serde_json::json!({
        "id": "1", "title": "Files", "app_id": "org.taoci.Files", "focused": true
    }))
    .unwrap()]);
    let note = |id: u32, app: &str, summary: &str, body: &str| {
        serde_json::from_value(serde_json::json!({
            "id": id, "app_name": app, "summary": summary, "body": body,
            "received_at_unix": 1_797_935_000u64 + u64::from(id) * 900
        }))
        .unwrap()
    };
    s.set_status(Status {
        volume: Some((46, false)),
        brightness: Some(70),
        battery: Some((82, false)),
        network: Some(Link {
            wireless: true,
            name: Some("Home 5G".into()),
        }),
        wifi: Some(true),
        bluetooth: Some(false),
        dnd: Some(false),
        unread: 2,
        notifications: vec![
            note(1, "Software", "Updates are ready", "12 packages can be updated. Restart when it suits you."),
            note(2, "Firefox", "Download finished", "taoci-gnulinux-amd64.iso was saved to Downloads, open the folder to check it before you write it to a USB stick."),
        ],
        ..Status::default()
    });
    let shot = |s: &mut CoreShell, name: &str| {
        let mut pm = draw::new_pixmap(w, h);
        draw::fill(
            &mut pm,
            0.0,
            0.0,
            w as f32,
            h as f32,
            draw::Rgba::hex(0x35506b, 255),
        );
        for l in s.layers() {
            draw::blit(&mut pm, &l.pixmap, l.rect.x, l.rect.y);
        }
        pm.save_png(out.join(format!("{name}.png"))).unwrap();
    };
    let y = f64::from(h - 20);
    s.pointer_press(420.0, y, PointerButton::Right);
    s.pointer_motion(420.0, y - 90.0);
    shot(&mut s, "app-menu");
    s.dismiss();
    // Right to left: action centre, clock, battery, volume, network, tray.
    for (name, x) in [
        ("actions", 1250.0),
        ("calendar", 1190.0),
        ("battery", 1135.0),
        ("volume", 1105.0),
        ("network", 1075.0),
        ("tray", 1045.0),
    ] {
        s.pointer_press(x, y, PointerButton::Left);
        println!("{name}: {:?}", s.panel());
        shot(&mut s, name);
        s.dismiss();
    }
}
