//! Login for the actions on services (phase 3). One password, whose argon2 hash systemd passes in the
//! environment (`MONIPI_PASSWORD_HASH`, from `/etc/monipi/secrets.env`, readable by root only). Sessions live in
//! memory: a restart logs everybody out. Without a hash, actions are off and the page stays read only.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::Result;

pub const COOKIE: &str = "monipi_session";
pub const SESSION_SECS: u64 = 30 * 86400;
pub const ENV_HASH: &str = "MONIPI_PASSWORD_HASH";
/// After this many wrong passwords in a row, logins wait `LOCK_SECS`.
const MAX_FAILURES: u32 = 5;
const LOCK_SECS: u64 = 60;

pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    // /dev/urandom stays available in the systemd sandbox (PrivateDevices keeps the pseudo devices).
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut buf)).is_err() {
        panic!("no randomness available: /dev/urandom cannot be read");
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn hash_password(password: &str) -> Result<String> {
    let mut salt = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    let salt = SaltString::encode_b64(&salt).map_err(|e| format!("salt: {e}"))?;
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| format!("hash: {e}"))?.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).map(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok()).unwrap_or(false)
}

#[derive(Debug, PartialEq)]
pub enum LoginError {
    /// No password configured: actions are off.
    Disabled,
    Wrong,
    /// Too many wrong passwords: try again in that many seconds.
    Locked(u64),
}

pub struct Auth {
    hash: Option<String>,
    sessions: Mutex<HashMap<String, Instant>>,
    failures: Mutex<(u32, Option<Instant>)>,
}

impl Auth {
    pub fn new(hash: Option<String>) -> Auth {
        Auth { hash: hash.filter(|h| PasswordHash::new(h).is_ok()), sessions: Mutex::default(), failures: Mutex::default() }
    }

    pub fn from_env() -> Auth {
        let raw = std::env::var(ENV_HASH).ok().filter(|h| !h.is_empty());
        let auth = Auth::new(raw.clone());
        if raw.is_some() && auth.hash.is_none() {
            eprintln!("{ENV_HASH} is not a valid argon2 hash: actions are off (monipi set-password)");
        }
        auth
    }

    pub fn enabled(&self) -> bool {
        self.hash.is_some()
    }

    /// Checks the password (slow on purpose: argon2) and opens a session.
    pub fn login(&self, password: &str) -> std::result::Result<String, LoginError> {
        let Some(hash) = &self.hash else { return Err(LoginError::Disabled) };
        {
            let f = self.failures.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(until) = f.1 {
                let now = Instant::now();
                if until > now {
                    return Err(LoginError::Locked((until - now).as_secs() + 1));
                }
            }
        }
        if !verify_password(password, hash) {
            let mut f = self.failures.lock().unwrap_or_else(|e| e.into_inner());
            f.0 += 1;
            if f.0 >= MAX_FAILURES {
                f.1 = Some(Instant::now() + Duration::from_secs(LOCK_SECS));
                eprintln!("{} wrong passwords in a row: logins locked for {LOCK_SECS} s", f.0);
            }
            return Err(LoginError::Wrong);
        }
        *self.failures.lock().unwrap_or_else(|e| e.into_inner()) = (0, None);
        let token = random_hex(32);
        let mut s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        s.retain(|_, exp| *exp > now);
        s.insert(token.clone(), now + Duration::from_secs(SESSION_SECS));
        Ok(token)
    }

    pub fn check(&self, token: Option<&str>) -> bool {
        let Some(token) = token else { return false };
        let s = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        s.get(token).is_some_and(|exp| *exp > Instant::now())
    }

    pub fn logout(&self, token: Option<&str>) {
        if let Some(t) = token {
            self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(t);
        }
    }
}

/// The session token in a `Cookie` header.
pub fn cookie_token(header: Option<&str>) -> Option<&str> {
    header?.split(';').find_map(|kv| kv.trim().strip_prefix(COOKIE)?.strip_prefix('='))
}

fn read_line_hidden(prompt: &str) -> Result<String> {
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    let fd = libc::STDIN_FILENO;
    let mut saved: libc::termios = unsafe { std::mem::zeroed() };
    let tty = unsafe { libc::isatty(fd) } == 1 && unsafe { libc::tcgetattr(fd, &mut saved) } == 0;
    if tty {
        let mut t = saved;
        t.c_lflag &= !libc::ECHO;
        t.c_lflag |= libc::ECHONL;
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) };
    }
    let mut line = String::new();
    let r = std::io::stdin().lock().read_line(&mut line);
    if tty {
        unsafe { libc::tcsetattr(fd, libc::TCSANOW, &saved) };
    }
    r?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

/// `monipi set-password`: asks the password twice (hidden), writes its hash to `secrets` (root only) and
/// restarts the service when it runs.
pub fn set_password(secrets: &Path) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(format!("run it as root (sudo): {} must stay readable by root only", secrets.display()).into());
    }
    let a = read_line_hidden("New password for the MoniPI page: ")?;
    if unsafe { libc::isatty(libc::STDIN_FILENO) } == 1 {
        let b = read_line_hidden("Again: ")?;
        if a != b {
            return Err("the two passwords are different".into());
        }
    }
    let n = a.chars().count();
    if n < 10 {
        return Err(format!("password too short: {n} characters, 10 minimum").into());
    }
    let hash = hash_password(&a)?;
    // Keep the other lines of the file, replace ours.
    let old = std::fs::read_to_string(secrets).unwrap_or_default();
    let mut text: String = old.lines().filter(|l| !l.starts_with(&format!("{ENV_HASH}="))).map(|l| format!("{l}\n")).collect();
    if text.is_empty() {
        text.push_str("# MoniPI secrets, read by systemd (EnvironmentFile). Root only.\n");
    }
    text.push_str(&format!("{ENV_HASH}='{hash}'\n"));
    if let Some(dir) = secrets.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = secrets.with_extension("tmp");
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, secrets)?;
    eprintln!("password saved in {}", secrets.display());
    let restarted = std::process::Command::new("systemctl").args(["try-restart", "monipi.service"]).status();
    if restarted.is_ok_and(|s| s.success()) {
        eprintln!("monipi restarted: actions are on");
    } else {
        eprintln!("restart MoniPI to use it: sudo systemctl restart monipi");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_and_sessions() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("wrong", &h));
        assert!(!verify_password("x", "garbage"));

        assert_eq!(Auth::new(None).login("x"), Err(LoginError::Disabled));
        assert!(!Auth::new(Some("garbage".into())).enabled());

        let auth = Auth::new(Some(h));
        assert!(auth.enabled());
        let t = auth.login("correct horse").unwrap();
        assert_eq!(t.len(), 64);
        assert!(auth.check(Some(&t)));
        assert!(!auth.check(Some("forged")));
        assert!(!auth.check(None));
        auth.logout(Some(&t));
        assert!(!auth.check(Some(&t)));

        for _ in 0..MAX_FAILURES {
            assert_eq!(auth.login("bad"), Err(LoginError::Wrong));
        }
        assert!(matches!(auth.login("correct horse"), Err(LoginError::Locked(_))));
    }

    #[test]
    fn cookies() {
        assert_eq!(cookie_token(Some("a=1; monipi_session=abc; b=2")), Some("abc"));
        assert_eq!(cookie_token(Some("monipi_session_x=1")), None);
        assert_eq!(cookie_token(None), None);
    }
}
