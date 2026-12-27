//! `glaze-lock-ui`: lock this Wayland session with the Glaze lock screen.
//!
//! Exit status: 0 once the user has unlocked (with `-f`, once the screen is
//! locked), 1 when it could not lock. Whoever starts it can then try another
//! locker. The compositor keeps the session locked if this process dies.

#[cfg(target_os = "linux")]
mod pam;
#[cfg(target_os = "linux")]
mod wayland;

const HELP: &str = "\
Lock the screen of this Glaze session.

Usage: glaze-lock-ui [-f | --preview]

  -f, --daemonize  return once the screen is locked
      --preview    write a picture of the lock screen to stdout, as a PNG
  -h, --help       show this help
  -V, --version    show the version";

fn main() -> std::process::ExitCode {
    let mut detach = false;
    let mut preview = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "-f" | "--daemonize" => detach = true,
            "--preview" => preview = true,
            "-h" | "--help" => {
                println!("{HELP}");
                return 0.into();
            }
            "-V" | "--version" => {
                println!("glaze-lock-ui {}", env!("CARGO_PKG_VERSION"));
                return 0.into();
            }
            _ => {
                eprintln!("glaze-lock-ui: unknown option {arg}\n\n{HELP}");
                return 2.into();
            }
        }
    }
    run(detach, preview)
}

#[cfg(target_os = "linux")]
fn run(detach: bool, preview: bool) -> std::process::ExitCode {
    let done = if preview {
        wayland::preview()
    } else {
        wayland::run(detach)
    };
    match done {
        Ok(()) => 0.into(),
        Err(e) => {
            eprintln!("glaze-lock-ui: {e}");
            1.into()
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_detach: bool, _preview: bool) -> std::process::ExitCode {
    eprintln!("glaze-lock-ui: only Linux has a Wayland session to lock");
    1.into()
}
