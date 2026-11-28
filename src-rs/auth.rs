use regex::Regex;
use reqwest::Client;
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug)]
pub struct MicrosoftSession {
    pub player_name: String,
    pub uuid: String,
    pub access_token: String,
    pub xuid: String,
    pub client_id: String,
    pub refresh_token: Option<String>,
    pub expires_at: SystemTime,
}

#[derive(Clone, Debug)]
pub struct DeviceLogin {
    pub verification_uri: String,
    pub user_code: String,
}

fn client_id_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-fA-F-]{36}$").expect("valid regex"))
}

fn build_http() -> Result<Client, String> {
    Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|e| format!("Ошибка HTTP-клиента: {e}"))
}

async fn request_json(
    http: &Client,
    url: &str,
    body: Option<(&str, &str)>,
    bearer: Option<&str>,
) -> Result<(u16, Value), String> {
    let mut req = http.request(
        if body.is_some() {
            reqwest::Method::POST
        } else {
            reqwest::Method::GET
        },
        url,
    );
    req = req.header("Accept", "application/json");
    if let Some(token) = bearer {
        req = req.bearer_auth(token);
    }
    if let Some((content_type, payload)) = body {
        req = req
            .header("Content-Type", content_type)
            .body(payload.to_string());
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("Сетевая ошибка ({url}): {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    let json = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| json!({}));
    Ok((status, json))
}

fn require_ok(status: u16, json: Value, step: &str) -> Result<Value, String> {
    if !(200..=299).contains(&status) {
        let msg = json
            .get("error_description")
            .and_then(|v| v.as_str())
            .or_else(|| json.get("errorMessage").and_then(|v| v.as_str()))
            .or_else(|| json.get("error").and_then(|v| v.as_str()))
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("HTTP {status}"));
        return Err(format!("{step}: {msg}"));
    }
    Ok(json)
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

async fn exchange_msa_for_minecraft<F>(
    http: &Client,
    client_id: &str,
    msa_token: &str,
    refresh_token: Option<String>,
    msa_expires_in: u64,
    mut status: F,
) -> Result<MicrosoftSession, String>
where
    F: FnMut(&str) + Send,
{
    status("Вход в Xbox Live…");
    let xbl_body = json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            "RpsTicket": format!("d={msa_token}")
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    })
    .to_string();
    let (s, j) = request_json(
        http,
        "https://user.auth.xboxlive.com/user/authenticate",
        Some(("application/json", &xbl_body)),
        None,
    )
    .await?;
    let xbl = require_ok(s, j, "Xbox Live")?;
    let xbl_token = xbl["Token"]
        .as_str()
        .ok_or("Xbox Live: нет Token")?
        .to_string();
    let user_hash = xbl["DisplayClaims"]["xui"][0]["uhs"]
        .as_str()
        .ok_or("Xbox Live: нет uhs")?
        .to_string();

    status("Проверка Xbox Security Token…");
    let xsts_body = json!({
        "Properties": {
            "SandboxId": "RETAIL",
            "UserTokens": [xbl_token]
        },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    })
    .to_string();
    let (s, j) = request_json(
        http,
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        Some(("application/json", &xsts_body)),
        None,
    )
    .await?;
    let xsts = require_ok(s, j, "Xbox XSTS")?;
    let xsts_token = xsts["Token"]
        .as_str()
        .ok_or("Xbox XSTS: нет Token")?
        .to_string();
    let xuid = xsts["DisplayClaims"]["xui"][0]["xid"]
        .as_str()
        .unwrap_or("")
        .to_string();

    status("Вход в Minecraft Services…");
    let mc_body = json!({
        "identityToken": format!("XBL3.0 x={user_hash};{xsts_token}")
    })
    .to_string();
    let (s, j) = request_json(
        http,
        "https://api.minecraftservices.com/authentication/login_with_xbox",
        Some(("application/json", &mc_body)),
        None,
    )
    .await?;
    let minecraft = require_ok(s, j, "Minecraft Services")?;
    let mc_token = minecraft["access_token"]
        .as_str()
        .ok_or("Minecraft Services: нет access_token")?
        .to_string();
    let mc_expires_in = minecraft["expires_in"].as_u64().unwrap_or(86400);

    let (s, j) = request_json(
        http,
        "https://api.minecraftservices.com/entitlements/mcstore",
        None,
        Some(&mc_token),
    )
    .await?;
    let entitlements = require_ok(s, j, "Проверка лицензии")?;
    let has_license = entitlements["items"]
        .as_array()
        .map(|arr| !arr.is_empty())
        .unwrap_or(false);
    if !has_license {
        return Err("На аккаунте не найдена лицензия Minecraft Java Edition.".to_string());
    }

    let (s, j) = request_json(
        http,
        "https://api.minecraftservices.com/minecraft/profile",
        None,
        Some(&mc_token),
    )
    .await?;
    let profile = require_ok(s, j, "Профиль Minecraft")?;
    let player_name = profile["name"]
        .as_str()
        .ok_or("Профиль Minecraft: нет name")?
        .to_string();
    let uuid = profile["id"]
        .as_str()
        .ok_or("Профиль Minecraft: нет id")?
        .to_string();

    let min_ttl = mc_expires_in.min(msa_expires_in).saturating_sub(60);
    let expires_at = SystemTime::now() + Duration::from_secs(min_ttl);

    Ok(MicrosoftSession {
        player_name,
        uuid,
        access_token: mc_token,
        xuid,
        client_id: client_id.to_string(),
        refresh_token,
        expires_at,
    })
}

pub async fn login<F1, F2>(
    client_id: &str,
    on_device_code: F1,
    mut status: F2,
) -> Result<MicrosoftSession, String>
where
    F1: FnOnce(DeviceLogin) + Send,
    F2: FnMut(&str) + Send,
{
    if !client_id_re().is_match(client_id) {
        return Err("Укажи корректный Microsoft Application (client) ID.".to_string());
    }
    let http = build_http()?;
    status("Запрос кода Microsoft…");

    let dev_form = form_encode(&[
        ("client_id", client_id),
        ("scope", "XboxLive.signin offline_access"),
    ]);
    let (s, j) = request_json(
        &http,
        "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode",
        Some(("application/x-www-form-urlencoded", &dev_form)),
        None,
    )
    .await?;
    let device = require_ok(s, j, "Microsoft OAuth")?;

    let device_code = device["device_code"]
        .as_str()
        .ok_or("Microsoft OAuth: нет device_code")?
        .to_string();
    let mut interval = device["interval"].as_u64().unwrap_or(5).max(1);
    let expires_in = device["expires_in"].as_u64().unwrap_or(900);
    let deadline = Instant::now() + Duration::from_secs(expires_in);

    let verification_uri = device["verification_uri"]
        .as_str()
        .unwrap_or("https://microsoft.com/link")
        .to_string();
    let user_code = device["user_code"].as_str().unwrap_or("").to_string();
    on_device_code(DeviceLogin {
        verification_uri,
        user_code,
    });

    let mut msa_token: Option<(String, Option<String>, u64)> = None;
    while Instant::now() < deadline && msa_token.is_none() {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        let tok_form = form_encode(&[
            ("client_id", client_id),
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ("device_code", &device_code),
        ]);
        let (code, token) = request_json(
            &http,
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/token",
            Some(("application/x-www-form-urlencoded", &tok_form)),
            None,
        )
        .await?;

        if (200..=299).contains(&code) {
            if let Some(acc) = token["access_token"].as_str() {
                let ref_tok = token["refresh_token"].as_str().map(|s| s.to_string());
                let ttl = token["expires_in"].as_u64().unwrap_or(3600);
                msa_token = Some((acc.to_string(), ref_tok, ttl));
            }
        } else {
            match token["error"].as_str() {
                Some("authorization_pending") => {}
                Some("slow_down") => interval += 5,
                Some("authorization_declined") => return Err("Вход Microsoft отменён.".to_string()),
                Some("expired_token") => {
                    return Err("Код Microsoft истёк. Запусти вход заново.".to_string())
                }
                _ => {
                    require_ok(code, token, "Microsoft OAuth")?;
                }
            }
        }
    }

    let (msa, refresh_tok, msa_ttl) =
        msa_token.ok_or_else(|| "Время ожидания входа Microsoft истекло.".to_string())?;

    exchange_msa_for_minecraft(&http, client_id, &msa, refresh_tok, msa_ttl, status).await
}

pub fn session_needs_refresh(session: &MicrosoftSession, now: SystemTime) -> bool {
    now >= session.expires_at
}

pub async fn refresh_if_needed<F>(
    session: &MicrosoftSession,
    mut status: F,
) -> Result<MicrosoftSession, String>
where
    F: FnMut(&str) + Send,
{
    if !session_needs_refresh(session, SystemTime::now()) {
        return Ok(session.clone());
    }
    let Some(ref refresh_tok) = session.refresh_token else {
        return Err("Сессия Microsoft истекла. Войди через Microsoft заново.".to_string());
    };
    let http = build_http()?;
    status("Обновление токена Microsoft…");
    let form = form_encode(&[
        ("client_id", &session.client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_tok),
        ("scope", "XboxLive.signin offline_access"),
    ]);
    let (code, token) = request_json(
        &http,
        "https://login.microsoftonline.com/consumers/oauth2/v2.0/token",
        Some(("application/x-www-form-urlencoded", &form)),
        None,
    )
    .await?;
    if !(200..=299).contains(&code) {
        return Err("Сессия Microsoft истекла. Войди через Microsoft заново.".to_string());
    }
    let msa = token["access_token"]
        .as_str()
        .ok_or("Не удалось обновить токен Microsoft. Войди заново.")?
        .to_string();
    let next_refresh = token["refresh_token"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| Some(refresh_tok.clone()));
    let msa_ttl = token["expires_in"].as_u64().unwrap_or(3600);

    exchange_msa_for_minecraft(
        &http,
        &session.client_id,
        &msa,
        next_refresh,
        msa_ttl,
        status,
    )
    .await
}
