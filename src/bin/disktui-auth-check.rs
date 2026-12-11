//! Diagnose how disktui can obtain root privileges.
//!
//! The check only runs `/bin/true`; it never touches disks or system settings.
//! Run it from the same terminal/session where disktui is started.

use std::io::{self, IsTerminal, Write};
use std::process::{Command, ExitCode, Stdio};

use disktui::operations::spawn_authenticated;
use disktui::utils::current_username;

fn clean(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // Drop ANSI CSI/OSC sequences.
            if let Some('[') = chars.peek() {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            } else {
                let _ = chars.next();
            }
            continue;
        }
        if c == '\r' {
            continue;
        }
        if c.is_control() && c != '\n' && c != '\t' {
            continue;
        }
        out.push(c);
    }
    out.trim().to_string()
}

struct EchoGuard {
    original: libc::termios,
}

impl EchoGuard {
    fn new(fd: libc::c_int) -> io::Result<Self> {
        let mut original = std::mem::MaybeUninit::<libc::termios>::uninit();
        if unsafe { libc::tcgetattr(fd, original.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let original = unsafe { original.assume_init() };
        let mut quiet = original;
        quiet.c_lflag &= !libc::ECHO;
        if unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &quiet) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { original })
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        unsafe {
            libc::tcsetattr(0, libc::TCSAFLUSH, &self.original);
        }
    }
}

fn read_password() -> io::Result<String> {
    let _guard = EchoGuard::new(0)?;
    eprint!("Password for this user: ");
    io::stderr().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    eprintln!();
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

fn show_session(user: &str) {
    println!("== session ==");
    println!(
        "user: {} (uid={}, euid={})",
        user,
        unsafe { libc::getuid() },
        unsafe { libc::geteuid() }
    );
    for key in ["XDG_SESSION_ID", "DISPLAY", "WAYLAND_DISPLAY"] {
        println!(
            "{}: {}",
            key,
            std::env::var(key).unwrap_or_else(|_| "<unset>".to_string())
        );
    }
    match std::fs::read_link("/proc/self/fd/0") {
        Ok(path) => println!("tty: {}", path.display()),
        Err(_) => println!("tty: <none>"),
    }

    let session = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "auto".to_string());
    match Command::new("loginctl")
        .args(["show-session", &session])
        .output()
    {
        Ok(output) => {
            let wanted = [
                "Id=", "User=", "Name=", "State=", "Active=", "Type=", "Desktop=", "Scope=",
            ];
            for line in output.stdout.split(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(line);
                if wanted.iter().any(|prefix| line.starts_with(prefix)) {
                    println!("{}", line.trim_end());
                }
            }
        }
        Err(_) => println!("loginctl: not available"),
    }
    println!();
}

fn show_faillock(user: &str) {
    println!("== faillock ==");
    match Command::new("faillock").args(["--user", user]).output() {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).to_string();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            let text = text.trim();
            if text.is_empty() {
                println!("no information");
            } else {
                println!("{}", text);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            println!("faillock not installed (no temporary lockout information)");
        }
        Err(e) => println!("faillock failed: {}", e),
    }
    println!();
}

fn run_authenticated(argv: &[&str], password: &str) -> Result<(bool, String), String> {
    let mut command = Command::new(argv[0]);
    command
        .args(&argv[1..])
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null());

    let session = spawn_authenticated(command, password)
        .map_err(|e| format!("could not start {}: {}", argv[0], e))?;
    let (status, output) = session
        .wait()
        .map_err(|e| format!("could not wait for {}: {}", argv[0], e))?;
    Ok((status.success(), clean(output.as_bytes())))
}

fn diagnose(name: &str, ok: bool, output: &str) {
    println!("== {} ==", name);
    println!("result: {}", if ok { "OK" } else { "FAILED" });
    if !output.is_empty() {
        println!("terminal output:");
        let lines: Vec<&str> = output.lines().collect();
        let start = lines.len().saturating_sub(20);
        for line in &lines[start..] {
            println!("  {}", line);
        }
    }
    println!();
}

fn main() -> ExitCode {
    if !io::stdin().is_terminal() {
        eprintln!("Run this program from an interactive terminal.");
        return ExitCode::from(2);
    }

    let user = current_username();
    println!("disktui authentication check");
    println!("This only runs /bin/true; it does not touch disks.\n");

    show_session(&user);
    show_faillock(&user);

    let password = match read_password() {
        Ok(password) if !password.is_empty() => password,
        Ok(_) => {
            eprintln!("No password entered.");
            return ExitCode::from(2);
        }
        Err(e) => {
            eprintln!("Could not read the password: {}", e);
            return ExitCode::from(2);
        }
    };

    let mut sudo_ok = false;
    let mut sudo_out = String::new();
    match run_authenticated(&["sudo", "-k", "--", "/bin/true"], &password) {
        Ok((ok, output)) => {
            sudo_ok = ok;
            sudo_out = output;
            diagnose("sudo", ok, &sudo_out);
        }
        Err(message) => {
            println!("== sudo ==\n{}\n", message);
        }
    }

    let mut pkexec_ok = false;
    let mut pkexec_out = String::new();
    match run_authenticated(&["pkexec", "/bin/true"], &password) {
        Ok((ok, output)) => {
            pkexec_ok = ok;
            pkexec_out = output;
            diagnose(
                "pkexec (same private-terminal method as disktui)",
                ok,
                &pkexec_out,
            );
        }
        Err(message) => {
            println!("== pkexec ==\n{}\n", message);
        }
    }

    let combined = format!("{}\n{}", sudo_out, pkexec_out).to_ascii_lowercase();
    println!("== diagnosis ==");
    if combined.contains("temporarily locked") || combined.contains("account is locked") {
        println!("The account is temporarily locked after failed login attempts.");
        println!(
            "Wait a few minutes, or run: faillock --user {} --reset",
            user
        );
    } else if sudo_ok && pkexec_ok {
        println!("Both sudo and pkexec accepted the password. Authentication works.");
    } else if sudo_ok && !pkexec_ok && combined.contains("no session for cookie") {
        println!("The password is CORRECT: sudo accepted it.");
        println!("pkexec failed because its internal polkit text agent lost the");
        println!("session/cookie. This is a polkit/pkexec limitation, not a wrong");
        println!("password. disktui automatically prefers sudo, so it will work.");
    } else if sudo_ok && !pkexec_ok {
        println!("The password is CORRECT: sudo accepted it.");
        println!("pkexec failed for another reason; see its output above.");
        println!("disktui will use sudo, so authentication should still work.");
    } else if !sudo_ok && pkexec_ok {
        println!("sudo did not accept the password, but pkexec did.");
        println!("disktui will fall back to pkexec on this system.");
    } else {
        println!("Neither sudo nor pkexec accepted the password.");
        println!("Check the password, or whether the account is locked.");
        println!(
            "To clear a temporary lock: faillock --user {} --reset",
            user
        );
    }
    println!();
    println!("Run this from the same terminal/session where disktui fails.");
    println!("If sudo works here but not inside disktui, report the full output above.");

    if sudo_ok || pkexec_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
