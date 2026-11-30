//! OAuth (authorization code + PKCE) against accounts.spotify.com.
//!
//! Two tokens are used, the same split spotify_player uses:
//! - the streaming login (Spotify's desktop client id) hands librespot an
//!   access token once; librespot then caches its own reusable credentials.
//! - the Web API token (ncspot's client id, which is in extended quota mode
//!   and predates the Nov 2024 Web API restrictions) is cached with its
//!   refresh token and refreshed in place.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const STREAM_CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
pub const WEB_CLIENT_ID: &str = "d420a117a32841c2b3474932e49fb54b";
/// Each client id only accepts the redirect URI it was registered with.
/// The Web API client id: your own Spotify app's id if configured (its own
/// rate-limit quota; register redirect URI http://127.0.0.1:8989/login), else
/// the widely shared ncspot id. Set via `RIFF_CLIENT_ID` or a one-line file
/// `data_dir()/client_id`.
pub fn web_client_id() -> &'static str {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let custom = std::env::var("RIFF_CLIENT_ID")
            .ok()
            .or_else(|| std::fs::read_to_string(data_dir().join("client_id")).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| s.len() == 32 && s.chars().all(|c| c.is_ascii_hexdigit()));
        match custom {
            Some(id) => {
                log::info!("auth: using your own Spotify client id");
                id
            }
            None => WEB_CLIENT_ID.to_string(),
        }
    })
}

fn redirect_uri(client_id: &str) -> &'static str {
    if client_id == WEB_CLIENT_ID {
        "http://127.0.0.1:8989/ncspot_login"
    } else {
        "http://127.0.0.1:8989/login"
    }
}
const AUTHORIZE_URL: &str = "https://accounts.spotify.com/authorize";
const TOKEN_URL: &str = "https://accounts.spotify.com/api/token";

pub const STREAM_SCOPES: &[&str] = &[
    "streaming",
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "app-remote-control",
    "user-personalized",
];

pub const WEB_SCOPES: &[&str] = &[
    "user-read-playback-state",
    "user-modify-playback-state",
    "user-read-currently-playing",
    "playlist-read-private",
    "playlist-read-collaborative",
    "playlist-modify-private",
    "playlist-modify-public",
    "user-follow-modify",
    "user-follow-read",
    "user-read-playback-position",
    "user-top-read",
    "user-read-recently-played",
    "user-library-modify",
    "user-library-read",
    "user-read-private",
];

/// Log out of the Web API: delete the cached token (and its refresh token) in
/// `dir`. Returns whether a token file was there.
pub fn delete_web_token_in(dir: &std::path::Path) -> std::io::Result<bool> {
    // Remove the token for the shared id and for a custom id, if any.
    let mut removed = false;
    let mut ids = vec![WEB_CLIENT_ID.to_string()];
    if let Ok(custom) = std::fs::read_to_string(dir.join("client_id")) {
        ids.push(custom.trim().to_string());
    }
    for id in ids {
        match std::fs::remove_file(dir.join(format!("{id}_token.json"))) {
            Ok(()) => removed = true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

/// The authorize URL of a login in progress, shown by the UI's login screen.
#[derive(Clone)]
pub struct PendingLogin {
    pub url: String,
    pub step: &'static str,
}

static PENDING: std::sync::Mutex<Option<PendingLogin>> = std::sync::Mutex::new(None);

pub fn pending_login() -> Option<PendingLogin> {
    PENDING.lock().ok().and_then(|p| p.clone())
}

struct ClearPending;
impl Drop for ClearPending {
    fn drop(&mut self) {
        if let Ok(mut p) = PENDING.lock() {
            *p = None;
        }
    }
}

pub fn data_dir() -> PathBuf {
    // RIFF_DATA_DIR redirects the login/cache elsewhere (used to test a second
    // account without disturbing the normal install).
    let dir = match std::env::var_os("RIFF_DATA_DIR") {
        Some(d) => PathBuf::from(d),
        None => dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("riff"),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Token {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix seconds.
    pub expires_at: u64,
}

impl Token {
    fn is_fresh(&self) -> bool {
        now() + 60 < self.expires_at
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: u64,
}

impl TokenResponse {
    fn into_token(self, previous_refresh: Option<String>) -> Token {
        Token {
            access_token: self.access_token,
            refresh_token: self.refresh_token.or(previous_refresh),
            expires_at: now() + self.expires_in,
        }
    }
}

/// Web API token with an on-disk cache, refreshed on demand.
pub struct TokenStore {
    client_id: &'static str,
    scopes: &'static [&'static str],
    path: PathBuf,
    token: tokio::sync::Mutex<Option<Token>>,
    http: reqwest::Client,
}

impl TokenStore {
    pub fn new(client_id: &'static str, scopes: &'static [&'static str], http: reqwest::Client) -> Self {
        let path = data_dir().join(format!("{client_id}_token.json"));
        let cached = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Token>(&b).ok());
        Self {
            client_id,
            scopes,
            path,
            token: tokio::sync::Mutex::new(cached),
            http,
        }
    }

    pub async fn access_token(&self) -> Result<String> {
        let mut guard = self.token.lock().await;
        if let Some(tok) = guard.as_ref() {
            if tok.is_fresh() {
                return Ok(tok.access_token.clone());
            }
            if let Some(refresh) = tok.refresh_token.clone() {
                match refresh_token(&self.http, self.client_id, &refresh).await {
                    Ok(new) => {
                        self.save(&new);
                        let access = new.access_token.clone();
                        *guard = Some(new);
                        return Ok(access);
                    }
                    Err(err) => log::warn!("token refresh failed, re-authenticating: {err:#}"),
                }
            }
        }
        let new = login(&self.http, self.client_id, self.scopes).await?;
        self.save(&new);
        let access = new.access_token.clone();
        *guard = Some(new);
        Ok(access)
    }

    /// Force a refresh on the next call (used after a 401).
    pub async fn invalidate(&self) {
        if let Some(tok) = self.token.lock().await.as_mut() {
            tok.expires_at = 0;
        }
    }

    fn save(&self, token: &Token) {
        if let Ok(bytes) = serde_json::to_vec_pretty(token) {
            let _ = std::fs::write(&self.path, bytes);
        }
    }
}

async fn refresh_token(http: &reqwest::Client, client_id: &str, refresh: &str) -> Result<Token> {
    let resp: TokenResponse = http
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
            ("client_id", client_id),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(resp.into_token(Some(refresh.to_string())))
}

/// Interactive PKCE login: opens the browser and waits for the redirect.
pub async fn login(http: &reqwest::Client, client_id: &str, scopes: &[&str]) -> Result<Token> {
    let verifier = random_url_safe(32);
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(Sha256::digest(verifier.as_bytes()));
    let state = random_url_safe(16);
    let scope = scopes.join(" ");
    let url = url::Url::parse_with_params(
        AUTHORIZE_URL,
        &[
            ("response_type", "code"),
            ("client_id", client_id),
            ("redirect_uri", redirect_uri(client_id)),
            ("scope", scope.as_str()),
            ("code_challenge_method", "S256"),
            ("code_challenge", challenge.as_str()),
            ("state", state.as_str()),
        ],
    )?;

    let listener = TcpListener::bind("127.0.0.1:8989").context("bind OAuth callback on 8989")?;
    let step = if client_id == STREAM_CLIENT_ID { "playback" } else { "library" };
    if let Ok(mut p) = PENDING.lock() {
        *p = Some(PendingLogin { url: url.to_string(), step });
    }
    let _clear = ClearPending;
    if std::env::var_os("RIFF_SHOT").is_some() {
        // Headless test runs never open a browser; the login screen shows the link.
        log::info!("login: not opening the browser in a RIFF_SHOT run");
    } else {
        open::that_in_background(url.as_str());
    }
    log::info!("waiting for Spotify login in the browser");

    let code = tokio::task::spawn_blocking(move || wait_for_code(listener, step))
        .await??;

    let resp: TokenResponse = http
        .post(TOKEN_URL)
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", redirect_uri(client_id)),
            ("client_id", client_id),
            ("code_verifier", verifier.as_str()),
        ])
        .timeout(Duration::from_secs(20))
        .send()
        .await?
        .error_for_status()
        .context("token exchange failed")?
        .json()
        .await?;
    Ok(resp.into_token(None))
}

/// Accept connections until one carries `?code=` (browsers also prefetch
/// /favicon.ico, which must be ignored).
fn wait_for_code(listener: TcpListener, step: &'static str) -> Result<String> {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let target = line.split_whitespace().nth(1).unwrap_or_default();
        let Ok(url) = url::Url::parse(&format!("http://localhost{target}")) else {
            continue;
        };
        if let Some((_, err)) = url.query_pairs().find(|(k, _)| k == "error") {
            respond(&mut stream, "200 OK", &callback_page(step, false));
            bail!("login refused: {err}");
        }
        if let Some((_, code)) = url.query_pairs().find(|(k, _)| k == "code") {
            respond(&mut stream, "200 OK", &callback_page(step, true));
            return Ok(code.into_owned());
        }
        respond(&mut stream, "404 Not Found", "");
    }
    bail!("OAuth listener closed")
}

fn respond(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let _ = stream.write_all(
        format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        )
        .as_bytes(),
    );
}

/// The page the browser lands on after approving (or declining) access.
fn callback_page(step: &str, ok: bool) -> String {
    let first = step == "library";
    let (title, body) = match (ok, first) {
        (true, true) => (
            "Library connected",
            "Riff can now see your playlists, albums and search. One more approval for playback will open next.",
        ),
        (true, false) => (
            "You're all set",
            "Riff can now play music on this Mac. Close this tab and head back to Riff.",
        ),
        (false, _) => (
            "Login cancelled",
            "Riff didn't get access. Go back to Riff and press \u{201c}Open login page again\u{201d} to retry.",
        ),
    };
    let accent = if ok { "#1ed760" } else { "#f15e6c" };
    let glyph = if ok {
        r##"<path d="M7 12.5l3.2 3.2L17 9" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"/>"##
    } else {
        r##"<path d="M8.5 8.5l7 7M15.5 8.5l-7 7" fill="none" stroke="#000" stroke-width="2.4" stroke-linecap="round"/>"##
    };
    let dot = |done: bool, current: bool| {
        let bg = if done { accent } else if current { "#fff" } else { "#3e3e3e" };
        format!(r##"<span style="width:{w}px;height:6px;border-radius:3px;background:{bg}"></span>"##, w = if current { 22 } else { 6 })
    };
    let dots = if first {
        dot(ok, false) + &dot(false, ok)
    } else {
        dot(true, false) + &dot(ok, false)
    };
    let close_hint = if ok && !first { "This tab will close itself in a moment." } else { "You can close this tab." };
    format!(
        r##"<!doctype html><html><head><meta charset="utf-8"><title>Riff · {title}</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>
*{{box-sizing:border-box;margin:0}}
html,body{{height:100%}}
body{{background:#000;color:#fff;font:16px/1.5 -apple-system,BlinkMacSystemFont,"SF Pro Text","Helvetica Neue",Arial,sans-serif;
display:flex;align-items:center;justify-content:center;-webkit-font-smoothing:antialiased;
background-image:radial-gradient(60% 50% at 50% 0%,{accent}26 0%,transparent 70%)}}
.card{{width:min(420px,calc(100vw - 32px));background:#121212;border-radius:16px;padding:44px 36px 32px;text-align:center;
box-shadow:0 24px 64px rgba(0,0,0,.6),inset 0 1px 0 rgba(255,255,255,.04);animation:in .5s cubic-bezier(.2,.8,.2,1)}}
.badge{{width:72px;height:72px;margin:0 auto 24px;border-radius:50%;background:{accent};display:flex;align-items:center;justify-content:center;
box-shadow:0 8px 28px {accent}55;animation:pop .45s .1s cubic-bezier(.3,1.6,.5,1) both}}
.badge svg{{width:40px;height:40px}}
.brand{{font-size:12px;font-weight:700;letter-spacing:.14em;text-transform:uppercase;color:#b3b3b3;margin-bottom:8px}}
h1{{font-size:28px;font-weight:800;letter-spacing:-.02em;margin-bottom:10px}}
p{{color:#b3b3b3;font-size:15px}}
.steps{{display:flex;gap:6px;justify-content:center;margin:28px 0 14px}}
.hint{{font-size:12px;color:#727272}}
@keyframes in{{from{{opacity:0;transform:translateY(12px)}}to{{opacity:1;transform:none}}}}
@keyframes pop{{from{{transform:scale(.4);opacity:0}}to{{transform:scale(1);opacity:1}}}}
</style></head><body>
<div class="card">
<div class="badge"><svg viewBox="0 0 24 24">{glyph}</svg></div>
<div class="brand">Riff</div>
<h1>{title}</h1>
<p>{body}</p>
<div class="steps">{dots}</div>
<div class="hint">{close_hint}</div>
</div>
{script}
</body></html>"##,
        script = if ok && !first { "<script>setTimeout(()=>window.close(),2500)</script>" } else { "" },
    )
}

fn random_url_safe(n: usize) -> String {
    let mut bytes = vec![0u8; n];
    rand::fill(bytes.as_mut_slice());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

#[cfg(test)]
mod tests {
    #[test]
    fn callback_pages_render() {
        for (step, ok) in [("library", true), ("playback", true), ("library", false)] {
            let html = super::callback_page(step, ok);
            assert!(html.starts_with("<!doctype html>"));
            if let Ok(dir) = std::env::var("RIFF_DUMP_DIR") {
                std::fs::write(format!("{dir}/callback-{step}-{ok}.html"), html).unwrap();
            }
        }
    }

    #[test]
    fn logout_deletes_only_the_web_token() {
        let dir = std::env::temp_dir().join(format!("riff-logout-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token = dir.join(format!("{}_token.json", super::WEB_CLIENT_ID));
        let other = dir.join("snapshot.json");
        std::fs::write(&token, b"{}").unwrap();
        std::fs::write(&other, b"{}").unwrap();
        assert!(super::delete_web_token_in(&dir).unwrap());
        assert!(!token.exists());
        assert!(other.exists(), "other cache files stay");
        // Already logged out: not an error.
        assert!(!super::delete_web_token_in(&dir).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
