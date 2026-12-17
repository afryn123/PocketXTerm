//! Interoperates with cloudflared's encrypted CLI transfer protocol.
//! Reference: cloudflare/cloudflared a7753e7d3d132c5d93987ed7cd021189edfce97f.
//! No browser cookies, bearer tokens, or HTTP response bodies are exposed to JS.
use crate::error::{AppError, AppResult};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine,
};
use crypto_box::{
    aead::{Aead, OsRng},
    PublicKey, SalsaBox, SecretKey,
};
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use url::Url;
use zeroize::{Zeroize, Zeroizing};

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn invalid() -> AppError {
    AppError::Cloudflare("Cloudflare authentication response could not be verified".into())
}

pub fn validate_hostname(host: &str) -> AppResult<String> {
    let canonical = host.trim().to_ascii_lowercase();
    if canonical.is_empty()
        || canonical.len() > 253
        || canonical.parse::<std::net::IpAddr>().is_ok()
        || canonical.split('.').count() < 2
        || canonical.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(AppError::InvalidInput(
            "Cloudflare requires a DNS hostname, without https://, a path or a port".into(),
        ));
    }
    Ok(canonical)
}

// Match the project's NDK-compatible ring backend; certificate verification stays enabled.
#[allow(deprecated)]
pub fn tls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn client() -> AppResult<reqwest::Client> {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let tls = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(tls_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|_| invalid())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(65))
        .user_agent("PocketXterm/0.1.0")
        .build()
        .map_err(|_| invalid())
}

async fn limited_body(
    mut response: reqwest::Response,
    maximum: usize,
) -> AppResult<Zeroizing<Vec<u8>>> {
    if response
        .content_length()
        .is_some_and(|n| n > maximum as u64)
    {
        return Err(invalid());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| invalid())? {
        if bytes.len() + chunk.len() > maximum {
            return Err(invalid());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AppInfo {
    pub host: String,
    pub auth_domain: String,
    pub audience: String,
}
impl AppInfo {
    /// Same Access application (team domain and audience); a token for one
    /// host may be reused for another host of the same application.
    pub fn same_scope(&self, other: &AppInfo) -> bool {
        self.auth_domain == other.auth_domain && self.audience == other.audience
    }
}
#[derive(Deserialize, Clone)]
struct Metadata {
    auth_domain: String,
    hostname: String,
    aud: String,
    #[serde(rename = "type")]
    kind: String,
    iat: u64,
}

fn auth_domain(value: &str) -> AppResult<String> {
    let candidate = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let url = Url::parse(&candidate).map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || !matches!(url.path(), "" | "/")
        || url.query().is_some()
        || url.fragment().is_some()
        || !host.ends_with(".cloudflareaccess.com")
    {
        return Err(invalid());
    }
    validate_hostname(host).map_err(|_| invalid())
}

async fn jwks(client: &reqwest::Client, domain: &str) -> AppResult<JwkSet> {
    let domain = auth_domain(domain)?;
    let response = client
        .get(format!("https://{domain}/cdn-cgi/access/certs"))
        .send()
        .await
        .map_err(|_| invalid())?;
    if !response.status().is_success() {
        return Err(invalid());
    }
    serde_json::from_slice(&limited_body(response, 128 * 1024).await?).map_err(|_| invalid())
}

fn signing_key(token: &str, keys: &JwkSet) -> AppResult<DecodingKey> {
    let header = decode_header(token).map_err(|_| invalid())?;
    // Cloudflare Access signs these tokens with RS256; reject alg confusion.
    if header.alg != Algorithm::RS256 {
        return Err(invalid());
    }
    let kid = header.kid.ok_or_else(invalid)?;
    let jwk = keys.find(&kid).ok_or_else(invalid)?;
    DecodingKey::from_jwk(jwk).map_err(|_| invalid())
}

fn verify_metadata(raw: &str, keys: &JwkSet, requested: &str) -> AppResult<Metadata> {
    let mut validation = Validation::new(Algorithm::RS256);
    validation.required_spec_claims.clear();
    validation.validate_exp = false;
    validation.validate_aud = false;
    let data = decode::<Metadata>(raw, &signing_key(raw, keys)?, &validation)
        .map_err(|_| invalid())?
        .claims;
    if data.kind != "match"
        || data.hostname.to_ascii_lowercase() != requested
        || data.iat > now() + 300
        || data.iat + 86400 < now()
        || data.aud.is_empty()
        || data.aud.len() > 256
        || !data
            .aud
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
    {
        return Err(invalid());
    }
    auth_domain(&data.auth_domain)?;
    Ok(data)
}

pub async fn discover(host: &str) -> AppResult<AppInfo> {
    let host = validate_hostname(host)?;
    let http = client()?;
    let response = http
        .head(format!("https://{host}/"))
        .header("cf-access-metadata-request", "true")
        .send()
        .await
        .map_err(|_| {
            AppError::Cloudflare("could not reach the Cloudflare Access application".into())
        })?;
    let raw = response.headers().get("cf-access-metadata").and_then(|v| v.to_str().ok()).filter(|s| s.len() <= 16384)
        .ok_or_else(|| AppError::Cloudflare("this hostname did not advertise Cloudflare Access; check its Access application policy".into()))?.to_owned();
    drop(response);
    // This unverified field selects only an HTTPS *.cloudflareaccess.com key URL.
    // It is never used as the accepted app identity until signature verification.
    let part = raw.split('.').nth(1).ok_or_else(invalid)?;
    let unverified: Metadata =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).map_err(|_| invalid())?)
            .map_err(|_| invalid())?;
    let domain = auth_domain(&unverified.auth_domain)?;
    let keys = jwks(&http, &domain).await?;
    let metadata = verify_metadata(&raw, &keys, &host)?;
    if auth_domain(&metadata.auth_domain)? != domain {
        return Err(invalid());
    }
    Ok(AppInfo {
        host,
        auth_domain: domain,
        audience: metadata.aud,
    })
}

#[derive(Serialize, Deserialize)]
pub struct TokenRecord {
    pub info: AppInfo,
    pub jwt: String,
    pub expires: u64,
}
/// Seconds before expiry at which a token is no longer used, so it cannot
/// expire in the middle of a handshake.
pub const EXPIRY_MARGIN: u64 = 30;
impl TokenRecord {
    pub fn is_fresh(&self) -> bool {
        self.expires > now() + EXPIRY_MARGIN
    }
    /// The same token, recorded for another host of the same application.
    pub fn for_app(&self, info: AppInfo) -> TokenRecord {
        TokenRecord {
            info,
            jwt: self.jwt.clone(),
            expires: self.expires,
        }
    }
}
impl Drop for TokenRecord {
    fn drop(&mut self) {
        self.jwt.zeroize();
    }
}
impl std::fmt::Debug for TokenRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TokenRecord(<redacted>)")
    }
}
#[derive(Deserialize, Clone)]
struct Claims {
    exp: u64,
    iat: u64,
}

pub async fn verify_token(info: &AppInfo, token: String) -> AppResult<TokenRecord> {
    let keys = jwks(&client()?, &info.auth_domain).await?;
    verify_token_with_keys(info, token, &keys)
}

fn verify_token_with_keys(info: &AppInfo, token: String, keys: &JwkSet) -> AppResult<TokenRecord> {
    let token = Zeroizing::new(token);
    if token.len() > 32768 {
        return Err(invalid());
    }
    let mut validation = Validation::new(Algorithm::RS256);
    validation.leeway = 15;
    validation.validate_nbf = true;
    validation.set_audience(&[&info.audience]);
    validation.set_issuer(&[format!("https://{}", info.auth_domain)]);
    validation.set_required_spec_claims(&["exp", "iss", "aud", "iat"]);
    let claims = decode::<Claims>(&token, &signing_key(&token, keys)?, &validation)
        .map_err(|_| invalid())?
        .claims;
    if claims.exp <= now() + EXPIRY_MARGIN || claims.iat > now() + 300 {
        return Err(invalid());
    }
    Ok(TokenRecord {
        info: info.clone(),
        jwt: token.to_string(),
        expires: claims.exp,
    })
}

pub struct Exchange {
    secret: SecretKey,
    pub browser_url: Url,
    pub transfer_url: Url,
}
impl Exchange {
    pub fn new(info: &AppInfo) -> AppResult<Self> {
        let secret = SecretKey::generate(&mut OsRng);
        let public = URL_SAFE.encode(secret.public_key().as_bytes());
        // Byte-for-byte the URL cloudflared builds (useHostOnly, sorted query,
        // no trailing slash, no close_interstitial): the Access edge only
        // hands the token to the relay for this exact shape.
        let redirect = format!(
            "https://{}?{}",
            info.host,
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("aud", &info.audience)
                .append_pair("token", &public)
                .finish()
        );
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("aud", &info.audience)
            .append_pair("edge_token_transfer", "true")
            .append_pair("redirect_url", &redirect)
            .append_pair("send_org_token", "true")
            .append_pair("token", &public)
            .finish();
        let browser_url = Url::parse(&format!("https://{}/cdn-cgi/access/cli?{query}", info.host))
            .map_err(|_| invalid())?;
        let relay = if info.auth_domain.ends_with(".fed.cloudflareaccess.com") {
            "login.fed.cloudflareaccess.org"
        } else {
            "login.cloudflareaccess.org"
        };
        // Exactly cloudflared's storeURL + "transfer/" + key. (Pushing a path
        // segment onto ".../transfer/" would produce "transfer//key".)
        let transfer_url =
            Url::parse(&format!("https://{relay}/transfer/{public}")).map_err(|_| invalid())?;
        Ok(Self {
            secret,
            browser_url,
            transfer_url,
        })
    }
    pub fn decrypt(&self, body: &[u8], service_public_key: &str) -> AppResult<Zeroizing<Vec<u8>>> {
        let bytes = STANDARD.decode(body).map_err(|_| invalid())?;
        if bytes.len() < 40 {
            return Err(invalid());
        }
        let key: [u8; 32] = URL_SAFE
            .decode(service_public_key)
            .map_err(|_| invalid())?
            .try_into()
            .map_err(|_| invalid())?;
        let cipher = SalsaBox::new(&PublicKey::from(key), &self.secret);
        let plain = cipher
            .decrypt(crypto_box::Nonce::from_slice(&bytes[..24]), &bytes[24..])
            .map_err(|_| invalid())?;
        Ok(Zeroizing::new(plain))
    }
    pub async fn receive(
        &self,
        info: &AppInfo,
        cancel: CancellationToken,
    ) -> AppResult<TokenRecord> {
        let http = client()?;
        let polling = async {
            let mut failures = 0u32;
            loop {
                // The relay long-polls (~55 s). On phones the app is often frozen
                // or loses its socket while the browser is in front, so transient
                // failures retry within the overall deadline instead of aborting.
                let response = match http.get(self.transfer_url.clone()).send().await {
                    Ok(response) if response.status().is_server_error() && failures < 20 => {
                        failures += 1;
                        drop(response);
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    Ok(response) => response,
                    Err(_) if failures < 20 => {
                        failures += 1;
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                    Err(_) => {
                        return Err(AppError::Cloudflare(
                            "Cloudflare login connection failed; retry sign in".into(),
                        ))
                    }
                };
                if response.status() == reqwest::StatusCode::OK {
                    let key = response
                        .headers()
                        .get("service-public-key")
                        .and_then(|v| v.to_str().ok())
                        .ok_or_else(invalid)?
                        .to_owned();
                    let body = limited_body(response, 128 * 1024).await?;
                    let plaintext = self.decrypt(&body, &key)?;
                    #[derive(Deserialize)]
                    struct Response {
                        app_token: String,
                    }
                    // The broader org token is intentionally not retained.
                    let payload: Response =
                        serde_json::from_slice(&plaintext).map_err(|_| invalid())?;
                    return verify_token(info, payload.app_token).await;
                }
                if response.status().is_server_error() || response.status().is_redirection() {
                    return Err(AppError::Cloudflare(
                        "Cloudflare login service is unavailable".into(),
                    ));
                }
                drop(response);
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        };
        tokio::select! { biased; _ = cancel.cancelled() => Err(AppError::Cancelled), result = tokio::time::timeout(Duration::from_secs(180), polling) => result.map_err(|_| AppError::Timeout)? }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rsa::{pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
    use std::sync::OnceLock;
    fn fixture() -> &'static (jsonwebtoken::EncodingKey, JwkSet) {
        static FIXTURE: OnceLock<(jsonwebtoken::EncodingKey, JwkSet)> = OnceLock::new();
        FIXTURE.get_or_init(|| {
            let private = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048).unwrap();
            let public = private.to_public_key();
            let keys = serde_json::from_value(serde_json::json!({"keys":[{"kty":"RSA","use":"sig","alg":"RS256","kid":"dummy-test-key","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]})).unwrap();
            (jsonwebtoken::EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes()), keys)
        })
    }
    fn signed(value: &serde_json::Value) -> String {
        let mut header = jsonwebtoken::Header::new(Algorithm::RS256);
        header.kid = Some("dummy-test-key".into());
        jsonwebtoken::encode(&header, value, &fixture().0).unwrap()
    }
    #[test]
    fn verifies_signed_metadata_and_rejects_spoofed_identity() {
        let mut value = serde_json::json!({"auth_domain":"team.cloudflareaccess.com","hostname":"ssh.example.com","aud":"abcdef1234","type":"match","iat":now()});
        assert!(verify_metadata(&signed(&value), &fixture().1, "ssh.example.com").is_ok());
        assert!(verify_metadata(&signed(&value), &fixture().1, "another.example.com").is_err());
        value["type"] = "wrong".into();
        assert!(verify_metadata(&signed(&value), &fixture().1, "ssh.example.com").is_err());
        value["type"] = "match".into();
        value["iat"] = (now() - 90000).into();
        assert!(verify_metadata(&signed(&value), &fixture().1, "ssh.example.com").is_err());
    }
    #[test]
    fn verifies_token_scope_signature_expiry_and_redaction() {
        let info = AppInfo {
            host: "ssh.example.com".into(),
            auth_domain: "team.cloudflareaccess.com".into(),
            audience: "abcdef1234".into(),
        };
        let good = serde_json::json!({"iss":"https://team.cloudflareaccess.com","aud":["abcdef1234"],"exp":now()+3600,"iat":now(),"nbf":now()-1});
        let raw = signed(&good);
        let record = verify_token_with_keys(&info, raw.clone(), &fixture().1).unwrap();
        assert!(!format!("{record:?}").contains(&raw));
        for (key, value) in [
            ("iss", serde_json::json!("https://evil.example")),
            ("aud", serde_json::json!(["another-app"])),
            ("exp", serde_json::json!(now() - 60)),
            ("nbf", serde_json::json!(now() + 3600)),
        ] {
            let mut bad = good.clone();
            bad[key] = value;
            assert!(
                verify_token_with_keys(&info, signed(&bad), &fixture().1).is_err(),
                "{key}"
            );
        }
        let mut tampered = raw.into_bytes();
        let last = tampered.len() - 8;
        tampered[last] = if tampered[last] == b'A' { b'B' } else { b'A' };
        assert!(
            verify_token_with_keys(&info, String::from_utf8(tampered).unwrap(), &fixture().1)
                .is_err()
        );
    }
    #[test]
    fn rejects_unsafe_endpoints() {
        for h in [
            "https://example.com",
            "user@example.com",
            "example.com:443",
            "127.0.0.1",
            "a.com/x",
            "a..com",
            "a.com\nX: secret",
        ] {
            assert!(validate_hostname(h).is_err(), "{h}");
        }
        assert_eq!(
            validate_hostname(" Argus.Arjism.com ").unwrap(),
            "argus.arjism.com"
        );
        for h in [
            "https://evil.com",
            "team.cloudflareaccess.com.evil.com",
            "https://team.cloudflareaccess.com@evil.com",
            "https://team.cloudflareaccess.com:8443",
            "https://team.cloudflareaccess.com/x",
        ] {
            assert!(auth_domain(h).is_err());
        }
    }
    #[tokio::test]
    #[ignore = "requires POCKETXTERM_CF_ACCESS_HOST, an Access-protected hostname; no credentials are used"]
    async fn live_access_discovery() {
        let host =
            std::env::var("POCKETXTERM_CF_ACCESS_HOST").expect("set POCKETXTERM_CF_ACCESS_HOST");
        let info = discover(&host).await.unwrap();
        assert!(info.auth_domain.ends_with(".cloudflareaccess.com"));
        let exchange = Exchange::new(&info).unwrap();
        assert_eq!(exchange.browser_url.host_str(), Some(info.host.as_str()));
    }
    #[test]
    fn exchange_matches_nacl_wire_format_and_is_fresh() {
        let info = AppInfo {
            host: "ssh.example.com".into(),
            auth_domain: "team.cloudflareaccess.com".into(),
            audience: "abc123".into(),
        };
        let exchange = Exchange::new(&info).unwrap();
        let other = Exchange::new(&info).unwrap();
        assert_ne!(exchange.transfer_url, other.transfer_url);
        assert_eq!(
            exchange.transfer_url.as_str(),
            format!(
                "https://login.cloudflareaccess.org/transfer/{}",
                URL_SAFE.encode(exchange.secret.public_key().as_bytes())
            )
        );
        assert_eq!(exchange.browser_url.path(), "/cdn-cgi/access/cli");
        // Same shape as cloudflared's buildRequestURL (sorted keys, host-only redirect).
        let public = URL_SAFE.encode(exchange.secret.public_key().as_bytes());
        let pairs: Vec<(String, String)> =
            exchange.browser_url.query_pairs().into_owned().collect();
        let keys: Vec<&str> = pairs.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "aud",
                "edge_token_transfer",
                "redirect_url",
                "send_org_token",
                "token"
            ]
        );
        let redirect = &pairs[2].1;
        assert!(redirect.starts_with("https://ssh.example.com?aud=abc123&token="));
        assert_eq!(
            Url::parse(redirect)
                .unwrap()
                .query_pairs()
                .find(|(k, _)| k == "token")
                .unwrap()
                .1,
            public
        );
        let sender = SecretKey::generate(&mut OsRng);
        let cipher = SalsaBox::new(&exchange.secret.public_key(), &sender);
        let nonce = crypto_box::Nonce::from_slice(&[7u8; 24]);
        let message = b"{\"app_token\":\"dummy\"}";
        let mut sealed = nonce.to_vec();
        sealed.extend(cipher.encrypt(nonce, message.as_slice()).unwrap());
        let body = STANDARD.encode(&sealed);
        let public = URL_SAFE.encode(sender.public_key().as_bytes());
        assert_eq!(
            &**exchange.decrypt(body.as_bytes(), &public).unwrap(),
            message
        );
        assert!(other.decrypt(body.as_bytes(), &public).is_err());
        sealed[25] ^= 1;
        assert!(exchange
            .decrypt(STANDARD.encode(&sealed).as_bytes(), &public)
            .is_err());
    }
}
