//! Password check through the system's PAM library.
//!
//! libpam is opened at run time, so building Glaze needs no PAM headers. The
//! lock screen opens it before it locks and refuses to start without it: a
//! screen that can't check a password must never be locked.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_CONV_ERR: c_int = 19;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_REFRESH_CRED: c_int = 0x10;

#[repr(C)]
struct Message {
    style: c_int,
    text: *const c_char,
}

#[repr(C)]
struct Response {
    text: *mut c_char,
    code: c_int,
}

type ConvFn = extern "C" fn(c_int, *mut *const Message, *mut *mut Response, *mut c_void) -> c_int;

#[repr(C)]
struct Conv {
    call: ConvFn,
    data: *mut c_void,
}

type Start =
    unsafe extern "C" fn(*const c_char, *const c_char, *const Conv, *mut *mut c_void) -> c_int;
type Step = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;

pub struct Pam {
    start: Start,
    authenticate: Step,
    setcred: Step,
    end: Step,
    service: CString,
    user: CString,
}

struct Talk<'a> {
    password: &'a CStr,
    said: Option<String>,
}

/// Answers every prompt with the password and keeps what PAM says, such as
/// "The account is locked due to 3 failed logins".
extern "C" fn converse(
    n: c_int,
    messages: *mut *const Message,
    out: *mut *mut Response,
    data: *mut c_void,
) -> c_int {
    if n <= 0 || messages.is_null() || out.is_null() || data.is_null() {
        return PAM_CONV_ERR;
    }
    // SAFETY: PAM passes `n` message pointers and the `data` given to
    // pam_start, which outlives the transaction. The responses come from the
    // C allocator because PAM frees them.
    unsafe {
        let talk = &mut *data.cast::<Talk>();
        let replies = libc::calloc(n as usize, std::mem::size_of::<Response>()).cast::<Response>();
        if replies.is_null() {
            return PAM_BUF_ERR;
        }
        for i in 0..n as usize {
            let message = &**messages.add(i);
            match message.style {
                PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                    (*replies.add(i)).text = libc::strdup(talk.password.as_ptr());
                }
                _ if !message.text.is_null() => {
                    let text = CStr::from_ptr(message.text).to_string_lossy();
                    let line = text.lines().next().unwrap_or_default().trim();
                    if !line.is_empty() {
                        talk.said = Some(line.to_owned());
                    }
                }
                _ => {}
            }
        }
        *out = replies;
    }
    PAM_SUCCESS
}

/// The PAM service to use: ours, else swaylock's, else the console login's.
/// An unknown service would fall to PAM's `other`, which denies everyone, so
/// having none of these is an error.
fn service(dirs: &[&Path]) -> Option<&'static str> {
    ["glaze-lock", "swaylock", "login"]
        .into_iter()
        .find(|name| dirs.iter().any(|d| d.join(name).is_file()))
}

impl Pam {
    pub fn open(user: &str) -> Result<Self, String> {
        let dirs = ["/etc/pam.d", "/usr/lib/pam.d"].map(Path::new);
        let service = service(&dirs).ok_or("no PAM service to check the password with")?;
        // SAFETY: plain dlopen/dlsym; the symbols have these C signatures in
        // every PAM implementation, and the library is never closed.
        unsafe {
            let lib = libc::dlopen(c"libpam.so.0".as_ptr(), libc::RTLD_NOW);
            if lib.is_null() {
                return Err("libpam.so.0 is not installed".into());
            }
            let symbol = |name: &CStr| {
                let at = libc::dlsym(lib, name.as_ptr());
                if at.is_null() {
                    Err(format!("libpam has no {}", name.to_string_lossy()))
                } else {
                    Ok(at)
                }
            };
            Ok(Pam {
                start: std::mem::transmute::<*mut c_void, Start>(symbol(c"pam_start")?),
                authenticate: std::mem::transmute::<*mut c_void, Step>(symbol(
                    c"pam_authenticate",
                )?),
                setcred: std::mem::transmute::<*mut c_void, Step>(symbol(c"pam_setcred")?),
                end: std::mem::transmute::<*mut c_void, Step>(symbol(c"pam_end")?),
                service: CString::new(service).expect("no NUL in a constant"),
                user: CString::new(user).map_err(|_| "bad user name")?,
            })
        }
    }

    /// Check `password`. The error is what PAM said about it, if anything.
    /// Blocks for as long as PAM wants, a few seconds after a wrong password.
    pub fn check(&self, password: &CStr) -> Result<(), Option<String>> {
        let mut talk = Talk {
            password,
            said: None,
        };
        let conv = Conv {
            call: converse,
            data: (&raw mut talk).cast(),
        };
        let mut handle = std::ptr::null_mut();
        // SAFETY: `conv` and `talk` live until pam_end below.
        let status = unsafe {
            let started = (self.start)(
                self.service.as_ptr(),
                self.user.as_ptr(),
                &conv,
                &mut handle,
            );
            if started != PAM_SUCCESS {
                return Err(None);
            }
            let status = (self.authenticate)(handle, 0);
            if status == PAM_SUCCESS {
                // Renews things like Kerberos tickets; failing is no reason to stay locked.
                (self.setcred)(handle, PAM_REFRESH_CRED);
            }
            (self.end)(handle, status);
            status
        };
        if status == PAM_SUCCESS {
            Ok(())
        } else {
            Err(talk.said)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn service_prefers_ours_and_never_guesses() {
        let dir = std::env::temp_dir().join(format!("glaze-lock-pam-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(service(&[&dir]), None);
        std::fs::write(dir.join("login"), "").unwrap();
        assert_eq!(service(&[&dir]), Some("login"));
        std::fs::write(dir.join("glaze-lock"), "").unwrap();
        assert_eq!(service(&[&dir]), Some("glaze-lock"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
