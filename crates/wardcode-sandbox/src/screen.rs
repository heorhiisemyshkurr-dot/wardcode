//! A screen for the agents (`look`): a virtual display with a browser in a container of
//! its own, so an agent can start the window or web page it built, click and type in it,
//! and see a screenshot. The project is read-only there, like for the Boss.

use crate::{Role, SandboxConfig, SandboxError, run_args, shell_quote as quote, validate_rel_path};

/// The image of the screen container: the Python image (with tkinter) plus a virtual
/// display, xdotool for clicks and keys, ImageMagick for screenshots, Chromium and Node.
pub const SCREEN_IMAGE: &str = "wardcode-screen:1";
pub const SCREEN_DOCKERFILE: &str = "FROM python:3.12\n\
RUN apt-get update && apt-get install -y --no-install-recommends \\\n\
      xvfb xdotool x11-utils imagemagick chromium fonts-dejavu-core nodejs npm \\\n\
    && rm -rf /var/lib/apt/lists/*\n";
/// The size of the virtual screen; screenshots are this size, so the coordinates an
/// agent reads off a screenshot are the ones it clicks.
pub const SCREEN_W: u32 = 1024;
pub const SCREEN_H: u32 = 768;
/// Longest wait an agent may ask for before the screenshot.
pub const MAX_WAIT_SECS: u64 = 30;
/// Port of the web server that serves a page to look at, inside the screen container.
pub const HTTP_PORT: u16 = 8765;

const SHOT_BEGIN: &str = "WARDCODE-SHOT-BEGIN";
const SHOT_END: &str = "WARDCODE-SHOT-END";
const LOG_BEGIN: &str = "WARDCODE-LOG-BEGIN";

pub fn screen_container_name(slug: &str) -> String {
    format!("wardcode-{slug}-screen")
}

/// `docker run` arguments of the screen container: like the Boss's (read-only project,
/// read-only shared home, same user), with the screen image and its own name.
pub fn screen_run_args(cfg: &SandboxConfig) -> Vec<String> {
    let mut c = cfg.clone();
    c.image = SCREEN_IMAGE.into();
    let boss = crate::container_name(&cfg.slug, Role::Boss);
    run_args(&c, Role::Boss)
        .into_iter()
        .map(|a| {
            if a == boss {
                screen_container_name(&cfg.slug)
            } else if a == "wardcode.role=boss" {
                "wardcode.role=screen".into()
            } else {
                a
            }
        })
        .collect()
}

/// One step after the app starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookAction {
    /// Left click at screen coordinates.
    Click { x: u32, y: u32 },
    /// Type text with the keyboard.
    Type(String),
    /// Press a key or a combination, xdotool names: "Return", "Escape", "ctrl+a".
    Key(String),
    /// Wait whole seconds.
    Wait(u64),
}

/// What to look at: a command that starts the app, or an HTML file to open.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LookRequest {
    pub command: Option<String>,
    /// An HTML file in the project, opened in the browser from a small web server whose
    /// root is the file's folder (so `dist/index.html` finds `/assets/…`).
    pub open: Option<String>,
    pub actions: Vec<LookAction>,
    /// Seconds between starting the app and the first action.
    pub wait_secs: u64,
}

/// A screenshot (PNG) and the last lines the app printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub log: String,
}

/// The shell script run in the screen container: start the display once, restart the
/// app (every look begins from a fresh start), do the actions, take the screenshot.
/// The old app is stopped by its process group, never with `pkill -f`: the pattern
/// would match this very script (it contains the app's command) and kill it.
pub fn look_script(req: &LookRequest) -> Result<String, SandboxError> {
    let mut server = String::new();
    let app = match (&req.open, &req.command) {
        (Some(path), _) => {
            // Served over http, not opened as a file: a built page (Vite, React) loads
            // "/assets/…" and module scripts, which a file:// page cannot (live: a blank
            // screenshot of a finished site). The file's folder is the site root.
            let path = validate_rel_path(path)?;
            let (dir, file) = match path.rsplit_once('/') {
                Some((d, f)) => (format!("/workspace/{d}"), f.to_string()),
                None => ("/workspace".to_string(), path.clone()),
            };
            server = format!(
                "if [ -f /tmp/http.pid ]; then kill $(cat /tmp/http.pid) 2>/dev/null; sleep 0.2; fi\n\
                 setsid python3 -m http.server {HTTP_PORT} --bind 127.0.0.1 --directory {} >/tmp/http.log 2>&1 </dev/null &\n\
                 echo $! > /tmp/http.pid\n\
                 i=0; while ! python3 -c 'import urllib.request as u; u.urlopen(\"http://127.0.0.1:{HTTP_PORT}/\")' 2>/dev/null; \
                 do i=$((i+1)); [ $i -gt 50 ] && break; sleep 0.1; done\n",
                quote(&dir)
            );
            format!(
                "chromium --no-sandbox --test-type --disable-gpu --disable-dev-shm-usage --no-first-run \
                 --no-default-browser-check --enable-logging=stderr --log-level=0 \
                 --user-data-dir=/tmp/chromium --window-position=0,0 \
                 --window-size={SCREEN_W},{SCREEN_H} --app=http://127.0.0.1:{HTTP_PORT}/{file}"
            )
        }
        (None, Some(c)) if !c.trim().is_empty() => c.trim().to_string(),
        _ => return Err(SandboxError::Docker("look needs a command that starts the app, or an .html file to open".into())),
    };
    let wait = req.wait_secs.min(MAX_WAIT_SECS);
    let mut s = format!(
        "export DISPLAY=:99 HOME=/tmp/screen-home; mkdir -p \"$HOME\"\n\
         if ! xdpyinfo >/dev/null 2>&1; then\n\
           setsid Xvfb :99 -screen 0 {SCREEN_W}x{SCREEN_H}x24 -nolisten tcp >/tmp/xvfb.log 2>&1 </dev/null &\n\
           i=0; while ! xdpyinfo >/dev/null 2>&1; do i=$((i+1)); [ $i -gt 50 ] && break; sleep 0.1; done\n\
         fi\n\
         if [ -f /tmp/app.pid ]; then kill -- -$(cat /tmp/app.pid) 2>/dev/null; kill $(cat /tmp/app.pid) 2>/dev/null; sleep 0.3; fi\n\
         cd /workspace\n\
         {server}\
         setsid sh -c {} >/tmp/app.log 2>&1 </dev/null &\n\
         echo $! > /tmp/app.pid\n\
         sleep {wait}\n",
        quote(&app)
    );
    for a in &req.actions {
        match a {
            LookAction::Click { x, y } => s.push_str(&format!("xdotool mousemove {x} {y} click 1\n")),
            LookAction::Type(t) => s.push_str(&format!("xdotool type --delay 60 -- {}\n", quote(t))),
            LookAction::Key(k) => s.push_str(&format!("xdotool key -- {}\n", quote(k))),
            LookAction::Wait(n) => s.push_str(&format!("sleep {}\n", n.min(&MAX_WAIT_SECS))),
        }
        s.push_str("sleep 0.3\n");
    }
    // A web page: the browser console (its log is mostly noise otherwise). A page whose
    // script never ran looked fine on the screenshot; only the console said why
    // ("blocked by CORS policy": a module script opened from a file).
    let log = if req.open.is_some() {
        "grep -a 'CONSOLE' /tmp/app.log | sed 's/^\\[[^]]*\\] //' | tail -n 20"
    } else {
        "tail -c 1500 /tmp/app.log"
    };
    s.push_str(&format!(
        "sleep 0.5\n\
         import -window root /tmp/shot.png\n\
         echo {SHOT_BEGIN}; base64 -w0 /tmp/shot.png; echo; echo {SHOT_END}\n\
         echo {LOG_BEGIN}; {log}\n"
    ));
    Ok(s)
}

/// The screenshot and the app's output from what [`look_script`] printed.
pub fn parse_look_output(stdout: &str, stderr: &str) -> Result<Screenshot, SandboxError> {
    let shot = stdout
        .split_once(SHOT_BEGIN)
        .and_then(|(_, rest)| rest.split_once(SHOT_END))
        .map(|(b64, _)| b64.trim())
        .filter(|b| !b.is_empty())
        .ok_or_else(|| SandboxError::Docker(format!("no screenshot was taken: {}", stderr.trim())))?;
    let png = decode_base64(shot).ok_or_else(|| SandboxError::Docker("the screenshot could not be read".into()))?;
    let log = stdout.split_once(LOG_BEGIN).map(|(_, l)| l.trim().to_string()).unwrap_or_default();
    Ok(Screenshot { png, log })
}

/// Standard base64 (with `=` padding); `None` on anything else.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&b| b == b'=').count();
        let mut n = 0u32;
        for &b in &chunk[..4 - pad] {
            n = (n << 6) | val(b)?;
        }
        n <<= 6 * pad as u32;
        let three = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&three[..3 - pad]);
    }
    Some(out)
}
