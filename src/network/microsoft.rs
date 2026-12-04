use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use uuid::Uuid;

const CLIENT_ID: &str = "00000000441cc96b";
const SCOPE: &str = "service::user.auth.xboxlive.com::MBI_SSL";
const DEVICE_CODE_URL: &str = "https://login.live.com/oauth20_connect.srf";
const TOKEN_URL: &str = "https://login.live.com/oauth20_token.srf";
const XBL_USER_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const XSTS_RELYING_PARTY: &str = "https://multiplayer.minecraft.net/";
const SESSION_START_URL: &str = "https://authorization.franchise.minecraft-services.net/api/v1.0/session/start";
const MULTIPLAYER_START_URL: &str = "https://authorization.franchise.minecraft-services.net/api/v1.0/multiplayer/session/start";
const PLAYFAB_TITLE_ID: &str = "20CA2";
const GAME_VERSION: &str = "1.21.130";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceCode {
    pub user_code: String,
    pub verification_uri: String,
    pub device_code: String,
    pub interval: u64,
    pub expires_in: u64,
}

pub fn parse_device_code(value: &Value) -> Option<DeviceCode> {
    Some(DeviceCode {
        user_code: value.get("user_code")?.as_str()?.to_owned(),
        verification_uri: value.get("verification_uri")?.as_str()?.to_owned(),
        device_code: value.get("device_code")?.as_str()?.to_owned(),
        interval: value.get("interval").and_then(Value::as_u64).unwrap_or(5),
        expires_in: value.get("expires_in").and_then(Value::as_u64).unwrap_or(900),
    })
}

pub fn xbox_token(value: &Value) -> Option<&str> {
    value.get("Token")?.as_str()
}

pub fn xsts_authorization(value: &Value) -> Option<String> {
    let token = xbox_token(value)?;
    let hash = value.pointer("/DisplayClaims/xui/0/uhs")?.as_str()?;
    Some(format!("XBL3.0 x={hash};{token}"))
}

pub fn session_field(value: &Value, field: &str) -> Option<String> {
    Some(value.pointer("/result")?.get(field)?.as_str()?.to_owned())
}

fn describe_failure(status: u16, body: &Value) -> String {
    let detail = ["error", "error_description", "XErr", "Message", "errorMessage"]
        .iter()
        .filter_map(|key| body.get(*key))
        .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
        .collect::<Vec<_>>()
        .join(": ");
    match detail.is_empty() {
        true => format!("HTTP {status}"),
        false => format!("HTTP {status} ({detail})"),
    }
}

pub fn store_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("gateway").join("microsoft.json")
}

#[derive(Clone)]
pub struct Microsoft {
    http: reqwest::Client,
    refresh_token: Arc<Mutex<Option<String>>>,
    store: PathBuf,
    device_id: Uuid,
}

impl Default for Microsoft {
    fn default() -> Self {
        Self::with_store(store_path())
    }
}

impl Microsoft {
    pub fn with_store(store: PathBuf) -> Self {
        let cached = std::fs::read(&store)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .and_then(|value| value.get("refresh_token")?.as_str().map(str::to_owned));
        Self {
            http: reqwest::Client::builder().timeout(REQUEST_TIMEOUT).build().expect("reqwest client builds with default settings"),
            refresh_token: Arc::new(Mutex::new(cached)),
            store,
            device_id: Uuid::new_v4(),
        }
    }

    fn save(&self, refresh_token: &str) {
        if let Some(parent) = self.store.parent() {
            _ = std::fs::create_dir_all(parent);
        }
        _ = std::fs::write(&self.store, json!({ "refresh_token": refresh_token }).to_string());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            _ = std::fs::set_permissions(&self.store, std::fs::Permissions::from_mode(0o600));
        }
    }

    async fn post(&self, request: reqwest::RequestBuilder, what: &str) -> Result<Value, String> {
        let response = request.send().await.map_err(|e| format!("{what}: request failed: {}", e.without_url()))?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        match status.is_success() {
            true => Ok(body),
            false => Err(format!("{what}: {}", describe_failure(status.as_u16(), &body))),
        }
    }

    async fn oauth(&self, params: &[(&str, &str)]) -> Result<Value, (u16, Value)> {
        let response = self.http.post(TOKEN_URL).form(params).send().await.map_err(|_| (0, Value::Null))?;
        let status = response.status();
        let body: Value = response.json().await.unwrap_or(Value::Null);
        match status.is_success() {
            true => Ok(body),
            false => Err((status.as_u16(), body)),
        }
    }

    async fn store_tokens(&self, body: &Value) -> Result<String, String> {
        let access = body.get("access_token").and_then(Value::as_str).ok_or("Microsoft token response had no access token")?.to_owned();
        if let Some(refresh) = body.get("refresh_token").and_then(Value::as_str) {
            self.save(refresh);
            *self.refresh_token.lock().await = Some(refresh.to_owned());
        }
        Ok(access)
    }

    async fn refreshed_access_token(&self) -> Result<String, String> {
        let refresh = self.refresh_token.lock().await.clone().ok_or("not signed in to Microsoft")?;
        let params = [("client_id", CLIENT_ID), ("grant_type", "refresh_token"), ("refresh_token", refresh.as_str()), ("scope", SCOPE)];
        match self.oauth(&params).await {
            Ok(body) => self.store_tokens(&body).await,
            Err((status, body)) => Err(format!("Microsoft token refresh: {}", describe_failure(status, &body))),
        }
    }

    pub async fn sign_in(&self, prompt: impl Fn(&DeviceCode)) -> Result<(), String> {
        if self.refresh_token.lock().await.is_some() && self.refreshed_access_token().await.is_ok() {
            return Ok(());
        }

        let request = self.http.post(DEVICE_CODE_URL).form(&[("client_id", CLIENT_ID), ("scope", SCOPE), ("response_type", "device_code")]);
        let code = parse_device_code(&self.post(request, "Microsoft device code").await?).ok_or("Microsoft device code response was malformed")?;
        prompt(&code);

        let mut interval = code.interval.max(1);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(code.expires_in);
        while tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_secs(interval)).await;
            let params = [
                ("client_id", CLIENT_ID),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", code.device_code.as_str()),
            ];
            match self.oauth(&params).await {
                Ok(body) => {
                    self.store_tokens(&body).await?;
                    return Ok(());
                }
                Err((_, body)) => match body.get("error").and_then(Value::as_str) {
                    Some("authorization_pending") => {}
                    Some("slow_down") => interval += 5,
                    _ => return Err(format!("Microsoft sign-in: {}", describe_failure(400, &body))),
                },
            }
        }
        Err("Microsoft sign-in timed out, start again to get a new code".into())
    }

    async fn xsts_authorization(&self, access_token: &str) -> Result<String, String> {
        let user = self.http.post(XBL_USER_URL).header("x-xbl-contract-version", "1").json(&json!({
            "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("t={access_token}") },
            "RelyingParty": "http://auth.xboxlive.com",
            "TokenType": "JWT",
        }));
        let user = self.post(user, "Xbox Live user token").await?;
        let user_token = xbox_token(&user).ok_or("Xbox Live user token response was malformed")?;

        let xsts = self.http.post(XSTS_URL).header("x-xbl-contract-version", "1").json(&json!({
            "Properties": { "SandboxId": "RETAIL", "UserTokens": [user_token] },
            "RelyingParty": XSTS_RELYING_PARTY,
            "TokenType": "JWT",
        }));
        let xsts = self.post(xsts, "Xbox Live XSTS token").await?;
        xsts_authorization(&xsts).ok_or_else(|| "Xbox Live XSTS response was malformed".into())
    }

    pub async fn multiplayer_token(&self, public_key: &str) -> Result<String, String> {
        let access_token = self.refreshed_access_token().await?;
        let xsts = self.xsts_authorization(&access_token).await?;

        let session = self.http.post(SESSION_START_URL).json(&json!({
            "device": {
                "applicationType": "MinecraftPE",
                "gameVersion": GAME_VERSION,
                "id": self.device_id.to_string(),
                "memory": "8589934592",
                "platform": "Windows10",
                "playFabTitleId": PLAYFAB_TITLE_ID,
                "storePlatform": "uwp.store",
                "treatmentOverrides": null,
                "type": "Windows10",
            },
            "user": { "language": "en", "languageCode": "en-US", "regionCode": "US", "token": xsts, "tokenType": "Xbox" },
        }));
        let session = self.post(session, "Minecraft session").await?;
        let authorization = session_field(&session, "authorizationHeader").ok_or("Minecraft session response was malformed")?;

        let multiplayer = self.http.post(MULTIPLAYER_START_URL).header("Authorization", authorization).json(&json!({ "publicKey": public_key }));
        let multiplayer = self.post(multiplayer, "Minecraft multiplayer session").await?;
        session_field(&multiplayer, "signedToken").ok_or_else(|| "Minecraft multiplayer session response was malformed".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_code_response_is_parsed() {
        let value = json!({ "user_code": "ABCD1234", "device_code": "dev", "verification_uri": "https://www.microsoft.com/link", "interval": 5, "expires_in": 900 });

        let code = parse_device_code(&value).unwrap();

        assert_eq!(code.user_code, "ABCD1234");
        assert_eq!(code.verification_uri, "https://www.microsoft.com/link");
        assert_eq!(code.interval, 5);
        assert!(parse_device_code(&json!({ "user_code": "x" })).is_none());
    }

    #[test]
    fn xsts_response_becomes_an_xbl_authorization_header() {
        let value = json!({ "Token": "tok", "DisplayClaims": { "xui": [{ "uhs": "hash" }] } });

        assert_eq!(xsts_authorization(&value).unwrap(), "XBL3.0 x=hash;tok");
        assert!(xsts_authorization(&json!({ "Token": "tok" })).is_none());
    }

    #[test]
    fn session_fields_are_read_from_the_result_object() {
        let value = json!({ "result": { "authorizationHeader": "MCToken abc", "signedToken": "jwt" } });

        assert_eq!(session_field(&value, "authorizationHeader").unwrap(), "MCToken abc");
        assert_eq!(session_field(&value, "signedToken").unwrap(), "jwt");
        assert!(session_field(&value, "missing").is_none());
    }

    #[test]
    fn failure_text_never_echoes_tokens() {
        let body = json!({ "error": "invalid_grant", "error_description": "expired", "access_token": "SECRET", "refresh_token": "SECRET" });

        let text = describe_failure(400, &body);

        assert!(text.contains("invalid_grant"));
        assert!(!text.contains("SECRET"));
    }

    #[tokio::test]
    async fn refresh_token_cache_roundtrips() {
        let path = std::env::temp_dir().join(format!("gateway-test-{}.json", Uuid::new_v4()));
        let first = Microsoft::with_store(path.clone());
        first.save("refresh-value");

        let second = Microsoft::with_store(path.clone());

        assert_eq!(second.refresh_token.lock().await.as_deref(), Some("refresh-value"));
        _ = std::fs::remove_file(path);
    }
}
