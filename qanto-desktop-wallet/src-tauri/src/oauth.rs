//! Provider account linking (Google / Facebook / Apple) for recovery
//! identity. Linking is an *identity* association only: it never stores or
//! transports wallet key material, so it can never unlock the keystore.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::Engine;
use rand::{rngs::OsRng, RngCore};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::settings::LinkedAccount;

const OAUTH_TIMEOUT: Duration = Duration::from_secs(180);

fn b64url(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn percent_decode(input: &str) -> String {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (hex(bytes[index + 1]), hex(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        out.push(high * 16 + low);
                        index += 3;
                    }
                    _ => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[derive(Deserialize)]
struct GoogleUserInfo {
    sub: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct GoogleToken {
    access_token: String,
}

#[derive(Deserialize)]
struct FacebookUserInfo {
    id: String,
    #[serde(default)]
    email: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct FacebookToken {
    access_token: String,
}

/// Run the OAuth PKCE loopback flow for `provider`.
///
/// * `client_id` — OAuth client/app id registered with the provider.
/// * `client_secret` — optional; required by some Facebook app types.
///
/// Google desktop clients use PKCE alone. Apple is rejected with an
/// actionable message because it requires a server-signed client secret and
/// `response_mode=form_post`.
pub async fn link_provider_impl(
    provider: &str,
    client_id: &str,
    client_secret: Option<&str>,
) -> Result<LinkedAccount, String> {
    let provider = provider.trim().to_ascii_lowercase();
    if client_id.trim().is_empty() {
        return Err(
            "provider client ID is not configured — add it in Settings → Linked accounts"
                .to_string(),
        );
    }
    if provider == "apple" {
        return Err(
            "Sign in with Apple needs an Apple Developer Services ID and a server-signed client \
             secret. Configure those with your Apple Developer account; until then use recovery \
             phrase restore for wallet access."
                .to_string(),
        );
    }
    if provider != "google" && provider != "facebook" {
        return Err(format!("unsupported provider: {provider}"));
    }

    let mut verifier_bytes = [0u8; 32];
    OsRng.fill_bytes(&mut verifier_bytes);
    let verifier = b64url(&verifier_bytes);
    let challenge = b64url(&Sha256::digest(verifier.as_bytes()));
    let mut state_bytes = [0u8; 16];
    OsRng.fill_bytes(&mut state_bytes);
    let state = b64url(&state_bytes);

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("cannot start local OAuth listener: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("cannot read OAuth listener address: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let auth_url = match provider.as_str() {
        "google" => format!(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope=openid%20email%20profile&code_challenge={}&code_challenge_method=S256&state={}&prompt=select_account",
            percent_encode(client_id.trim()),
            percent_encode(&redirect_uri),
            percent_encode(&challenge),
            percent_encode(&state)
        ),
        _ => format!(
            "https://www.facebook.com/v19.0/dialog/oauth?client_id={}&redirect_uri={}&response_type=code&scope=email,public_profile&code_challenge={}&code_challenge_method=S256&state={}",
            percent_encode(client_id.trim()),
            percent_encode(&redirect_uri),
            percent_encode(&challenge),
            percent_encode(&state)
        ),
    };

    std::process::Command::new("open")
        .arg(&auth_url)
        .spawn()
        .map_err(|e| format!("cannot open the system browser: {e}"))?;

    let state_for_task = state.clone();
    let callback = tokio::task::spawn_blocking(move || {
        listener.set_nonblocking(false).ok();
        let (mut stream, _) = listener
            .accept()
            .map_err(|e| format!("OAuth callback accept failed: {e}"))?;
        let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
        let mut request_line = String::new();
        reader
            .read_line(&mut request_line)
            .map_err(|e| format!("OAuth callback read failed: {e}"))?;
        let query = request_line
            .split_whitespace()
            .nth(1)
            .and_then(|path| path.split_once('?').map(|(_, q)| q.to_string()))
            .ok_or_else(|| "OAuth callback missing query parameters".to_string())?;
        let mut code = None;
        let mut returned_state = None;
        let mut provider_error = None;
        for pair in query.split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let decoded = percent_decode(value);
            match key {
                "code" => code = Some(decoded),
                "state" => returned_state = Some(decoded),
                "error" => provider_error = Some(decoded),
                _ => {}
            }
        }
        let outcome = if let Some(error) = provider_error {
            Err(format!("provider returned an error: {error}"))
        } else if returned_state.as_deref() != Some(state_for_task.as_str()) {
            Err("OAuth state mismatch — link request rejected".to_string())
        } else {
            code.ok_or_else(|| "OAuth callback did not include an authorization code".to_string())
        };
        let (title, message) = if outcome.is_ok() {
            (
                "Account linked",
                "You can close this tab and return to the wallet.",
            )
        } else {
            (
                "Link failed",
                "Return to the wallet for details, then try again.",
            )
        };
        let body = format!(
            "<html><body \
             style=\"font-family:system-ui;background:#05070f;color:#e6ecff;display:flex;\
             align-items:center;justify-content:center;height:100vh\"><div \
             style=\"text-align:center\"><h2>Qanto</h2><p><strong>{title}.</strong> \
             {message}</p></div></body></html>"
        );
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: \
             {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
        outcome
    });

    let code = tokio::time::timeout(OAUTH_TIMEOUT, callback)
        .await
        .map_err(|_| "OAuth link timed out after 3 minutes".to_string())?
        .map_err(|e| format!("OAuth listener task failed: {e}"))??;

    let client = reqwest::Client::new();
    let linked = match provider.as_str() {
        "google" => {
            let token: GoogleToken = client
                .post("https://oauth2.googleapis.com/token")
                .form(&[
                    ("code", code.as_str()),
                    ("client_id", client_id.trim()),
                    ("redirect_uri", redirect_uri.as_str()),
                    ("grant_type", "authorization_code"),
                    ("code_verifier", verifier.as_str()),
                ])
                .send()
                .await
                .map_err(|e| format!("Google token exchange failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("Google token response invalid: {e}"))?;
            let info: GoogleUserInfo = client
                .get("https://openidconnect.googleapis.com/v1/userinfo")
                .bearer_auth(&token.access_token)
                .send()
                .await
                .map_err(|e| format!("Google profile request failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("Google profile response invalid: {e}"))?;
            LinkedAccount {
                provider: "google".to_string(),
                account_id: info.sub,
                email: info.email,
                name: info.name,
                linked_at: now_unix(),
            }
        }
        _ => {
            let mut form = vec![
                ("code", code.as_str()),
                ("client_id", client_id.trim()),
                ("redirect_uri", redirect_uri.as_str()),
                ("code_verifier", verifier.as_str()),
            ];
            if let Some(secret) = client_secret.map(str::trim).filter(|s| !s.is_empty()) {
                form.push(("client_secret", secret));
            }
            let token: FacebookToken = client
                .get("https://graph.facebook.com/v19.0/oauth/access_token")
                .query(&form)
                .send()
                .await
                .map_err(|e| format!("Facebook token exchange failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("Facebook token response invalid: {e}"))?;
            let info: FacebookUserInfo = client
                .get("https://graph.facebook.com/me")
                .query(&[
                    ("fields", "id,name,email"),
                    ("access_token", token.access_token.as_str()),
                ])
                .send()
                .await
                .map_err(|e| format!("Facebook profile request failed: {e}"))?
                .json()
                .await
                .map_err(|e| format!("Facebook profile response invalid: {e}"))?;
            LinkedAccount {
                provider: "facebook".to_string(),
                account_id: info.id,
                email: info.email,
                name: info.name,
                linked_at: now_unix(),
            }
        }
    };

    Ok(linked)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::{b64url, percent_decode, percent_encode};

    #[test]
    fn percent_encode_leaves_unreserved_characters_alone() {
        assert_eq!(percent_encode("abc-_.~XYZ019"), "abc-_.~XYZ019");
    }

    #[test]
    fn percent_encode_escapes_reserved_characters() {
        assert_eq!(percent_encode("a b&c=d+/"), "a%20b%26c%3Dd%2B%2F");
    }

    #[test]
    fn percent_decode_reverses_percent_encode() {
        let original = "code=abc 123&scope=openid+profile /";
        assert_eq!(percent_decode(&percent_encode(original)), original);
    }

    #[test]
    fn percent_decode_treats_plus_as_space() {
        assert_eq!(percent_decode("a+b"), "a b");
    }

    #[test]
    fn percent_decode_leaves_invalid_escapes_literal() {
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn b64url_is_unpadded_and_url_safe() {
        // 0xFB 0xFF is "+/8" in standard base64 and "-_8" in URL-safe form.
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
        let encoded = b64url(b"hello world?");
        assert!(!encoded.contains('='));
        assert!(!encoded.contains('+'));
        assert!(!encoded.contains('/'));
    }
}
