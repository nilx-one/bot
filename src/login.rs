// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

//! AIS login transport: the bot requests a Core-hosted, one-use OIDC
//! authorization transaction, then claims its verified callback for the
//! original `/login` message. It does not construct its own state/nonce, verify identity,
//! exchange codes, hold Bond sessions or tokens, or link accounts.

use ring::{
    hmac,
    signature::{Ed25519KeyPair, KeyPair as _},
};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// `nilxone_api::bot_login::SIGNATURE_HEADER`.
const SIGNATURE_HEADER: &str = "x-0x1-telegram-bot-signature";
const START_PATH: &str = "/api/v1/telegram/login/start";
/// Where "not you?" after a noticed sign-in attempt leads: the identity
/// service's password change, shown for 0x1. Changing the password there
/// signs the Bond out everywhere, this chat included.
pub const PASSWORD_CHANGE_URL: &str = "https://auth.aiaiaiai.org/password?client_id=0x1";
/// `nilxone_api::bot_login::CHAT_LOCATION_PATH`.
const LOCATION_PATH: &str = "/api/v1/telegram/location";
/// `nilxone_api::bot_login::CHAT_PROFILE_PATH`.
const PROFILE_PATH: &str = "/api/v1/telegram/profile";
/// `nilxone_api::bot_login::CHAT_AVATAR_PATH`.
const AVATAR_PATH: &str = "/api/v1/telegram/avatar";
/// `nilxone_api::bot_login::CONFIRM_PATH`, on the same product host.
const CONFIRM_PATH: &str = "/api/v1/telegram/login/confirm";

use reqwest::{Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use url::Url;

/// A configured, authenticated product host endpoint, not the public AIS URL.
/// The host is responsible for binding this request to a verified provider
/// sender and creating durable, replay-safe OAuth state + PKCE.
#[derive(Clone)]
pub struct LoginGateway {
    http: Client,
    start_url: Url,
    /// Derived from the bot's own Telegram token: the bot holds no other
    /// credential for the product host.
    key: Arc<Ed25519KeyPair>,
    registered_callback: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginError {
    Unavailable,
    InvalidResponse,
    /// Core has no verified browser step for this sender, chat and `/login`
    /// message: unfinished, expired or already used.
    NotConfirmable,
    /// The browser step reached Core and failed; this `/login` is over.
    Failed,
}

/// Core's answer to a confirmation: the chat has its own product session.
/// A projection for display only; it authorizes nothing in the bot.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSession {
    pub profile_id: String,
    pub pub_dress: Option<String>,
    /// Single Active Client: false while the Mini App or a browser is active.
    pub active: bool,
}

#[derive(Deserialize)]
pub(crate) struct BondProfile {
    pub pub_dress: Option<String>,
    pub experience: ProfileExperience,
    /// The Bond's 3D model, absent until one is chosen.
    #[serde(default)]
    pub avatar_model: Option<String>,
}

/// `nilxone_api::bot_login::ChatAvatarBody`: whose 3D model a choice names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AvatarBody {
    Bond,
    Avaia,
}

impl AvatarBody {
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Bond => "bond",
            Self::Avaia => "avaia",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "bond" => Some(Self::Bond),
            "avaia" => Some(Self::Avaia),
            _ => None,
        }
    }

    /// Core's catalogue, `BOND_AVATAR_MODELS` and `AVAIA_AVATAR_MODELS`,
    /// with the names the web client shows. A Bond and its Avaia never share
    /// a model; Core refuses any id outside its own list.
    #[must_use]
    pub const fn models(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Bond => &[
                ("sky-study", "Sky"),
                ("dasha-study", "Dasha"),
                ("kai-study", "Kai"),
                ("dasha-v2-study", "Dasha 2.0"),
            ],
            Self::Avaia => &[("avaia", "Avaia"), ("avaia-cleaner", "Avaia-прибиральниця")],
        }
    }

    /// The catalogue's own id and name for `id`, if this body wears it.
    #[must_use]
    pub fn model(self, id: &str) -> Option<(&'static str, &'static str)> {
        self.models()
            .iter()
            .copied()
            .find(|(model, _)| *model == id)
    }
}

/// Core's answer to a 3D model choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarChoice {
    Stored,
    /// The chat has no live session: `/login` first.
    SignInRequired,
    /// Another client of the owner is active.
    Inactive,
    /// The Bond has no Avaia yet.
    AvaiaUnavailable,
    /// A handoff between the owner's clients is under way.
    Frozen,
}

/// The `action_id` of one press: the same for every delivery of that
/// Telegram callback query, and different for every other press. Core applies
/// one action at most once, so a retry cannot undo a later choice.
#[must_use]
pub fn press_action_id(callback_query_id: &str) -> String {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        format!("nilxone/telegram-press/v1\n{callback_query_id}").as_bytes(),
    );
    encode_hex(&digest.as_ref()[..16])
}

#[derive(Deserialize)]
pub(crate) struct ProfileExperience {
    pub authority: String,
    pub bond_xp: u64,
    pub avaia_xp: u64,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ProfileSection {
    Bond,
    Avaia,
    Wallet,
    Subscription,
    Memberships,
}

/// The `memberships` profile section: the owner's own Business Bond
/// memberships. `None` when the session has no bound Bond.
#[derive(Deserialize)]
pub(crate) struct MembershipsProfile {
    pub memberships: Option<Vec<Membership>>,
}

#[derive(Deserialize)]
pub(crate) struct Membership {
    pub business: String,
    pub role: String,
}

impl Membership {
    /// Core's role value in Ukrainian; an unknown value is shown as is.
    pub fn role_label(&self) -> &str {
        match self.role.as_str() {
            "member" => "учасник",
            "special_member" => "спеціальний учасник",
            "maintainer" => "супровідник",
            "administrator" => "адміністратор",
            "co_owner" => "співвласник",
            "owner" => "власник",
            other => other,
        }
    }
}

/// The `subscription` profile section: Core's projection of the owner's
/// subscription clock. `None` when the session has no bound Bond.
#[derive(Deserialize)]
pub(crate) struct SubscriptionProfile {
    pub subscription: Option<Subscription>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Subscription {
    None,
    Active {
        tier: SubscriptionTier,
        tier_ends_at_ms: u64,
        ends_at_ms: u64,
    },
    /// Core could not read the clock, or a kind this bot does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SubscriptionTier {
    Special,
    Exclusive,
}

#[derive(Deserialize)]
pub(crate) struct AvaiaProfile {
    pub avaia: Option<OwnedAvaia>,
}

#[derive(Deserialize)]
pub(crate) struct OwnedAvaia {
    pub pub_dress: String,
    pub configured: bool,
    pub location: Option<AvaiaLocation>,
    /// The Avaia's 3D model, absent until one is chosen.
    #[serde(default)]
    pub avatar_model: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct AvaiaLocation {
    pub latitude_e7: i32,
    pub longitude_e7: i32,
}

#[derive(Deserialize)]
pub(crate) struct WalletProfile {
    pub seeds: Option<u64>,
    pub recent: Option<Vec<SeedsEntry>>,
}

#[derive(Deserialize)]
pub(crate) struct SeedsEntry {
    pub kind: SeedsEntryKind,
    pub delta: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SeedsEntryKind {
    Starter,
    Find,
    Sale,
    Craft,
    Subscription,
    #[serde(other)]
    Other,
}

impl SeedsEntryKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Starter => "Стартове нарахування",
            Self::Find => "Знахідка",
            Self::Sale => "Продаж",
            Self::Craft => "Крафт",
            Self::Subscription => "Підписка",
            Self::Other => "Операція",
        }
    }
}

#[derive(Serialize)]
struct ChatProfileRequest {
    version: u8,
    provider: &'static str,
    provider_actor_id: u64,
    chat_id: i64,
    #[serde(skip_serializing_if = "is_bond_section")]
    section: ProfileSection,
}

fn is_bond_section(section: &ProfileSection) -> bool {
    matches!(section, ProfileSection::Bond)
}

#[derive(Serialize)]
struct StartRequest {
    version: u8,
    provider: &'static str,
    provider_actor_id: u64,
    chat_id: i64,
    message_id: i32,
}

impl StartRequest {
    fn from_verified_update(provider_actor_id: u64, chat_id: i64, message_id: i32) -> Self {
        Self {
            version: 1,
            provider: "telegram",
            provider_actor_id,
            chat_id,
            message_id,
        }
    }
}

#[derive(Deserialize)]
struct StartResponse {
    authorization_url: String,
    expires_in_seconds: u64,
}

const SIGNING_SEED_DOMAIN: &[u8] = b"0x1-telegram-bot-signing-seed-v2";
const REQUEST_DOMAIN: &str = "0x1-telegram-bot-request-v2";

fn bot_signing_key(token: &str) -> Result<Ed25519KeyPair, &'static str> {
    let seed = hmac::sign(
        &hmac::Key::new(hmac::HMAC_SHA256, token.trim().as_bytes()),
        SIGNING_SEED_DOMAIN,
    );
    Ed25519KeyPair::from_seed_unchecked(seed.as_ref()).map_err(|_| "cannot derive Bot workload key")
}

fn encode_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut value, byte| {
        let _ = write!(value, "{byte:02x}");
        value
    })
}

/// Public verification metadata only. The private key is never exported.
pub fn gateway_public_key(token: &str) -> Result<String, &'static str> {
    Ok(encode_hex(bot_signing_key(token)?.public_key().as_ref()))
}

impl LoginGateway {
    /// Disabled if both settings are missing; a partial configuration fails at
    /// startup rather than running with a weaker login flow. `bot_token` is
    /// the `@nilxone_bot` token the bot already runs with.
    pub fn from_env(bot_token: &str) -> Result<Option<Self>, &'static str> {
        for retired in [
            "BOT_GATEWAY_SERVICE_TOKEN",
            "BOT_AIS_SIGNING_SEED",
            "BOT_AIS_KEY_ID",
        ] {
            if std::env::var_os(retired).is_some() {
                return Err(
                    "the bot signs login requests with TELEGRAM_BOT_TOKEN; remove BOT_AIS_SIGNING_SEED, BOT_AIS_KEY_ID and BOT_GATEWAY_SERVICE_TOKEN",
                );
            }
        }
        let start = std::env::var("BOT_LOGIN_START_URL").ok();
        let callback = std::env::var("BOT_OIDC_CALLBACK_URL").ok();
        match (start, callback) {
            (None, None) => Ok(None),
            (Some(start), Some(callback)) => Self::new(&start, bot_token, callback).map(Some),
            _ => Err("configure BOT_LOGIN_START_URL and BOT_OIDC_CALLBACK_URL together"),
        }
    }

    fn new(
        start_url: &str,
        bot_token: &str,
        registered_callback: String,
    ) -> Result<Self, &'static str> {
        let bot_token = bot_token.trim();
        let valid_token = bot_token.split_once(':').is_some_and(|(id, secret)| {
            !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !secret.is_empty()
        });
        if !valid_token {
            return Err("TELEGRAM_BOT_TOKEN is not a Telegram Bot API token");
        }
        let start_url = Url::parse(start_url).map_err(|_| "invalid gateway URL")?;
        let callback = Url::parse(&registered_callback).map_err(|_| "invalid callback URL")?;
        // Start and confirm always go to this one HTTPS endpoint: a host name
        // says nothing about the network it resolves on, so there is no
        // plain-HTTP exception for "internal" names.
        if start_url.scheme() != "https"
            || start_url.host_str().is_none()
            || start_url.port().is_some()
            || !start_url.username().is_empty()
            || start_url.password().is_some()
            || start_url.fragment().is_some()
            || start_url.query().is_some()
            || start_url.path() != START_PATH
            || callback.scheme() != "https"
            || callback.host_str().is_none()
            || callback.path() != "/api/v1/telegram/login/callback"
            || !callback.username().is_empty()
            || callback.password().is_some()
            || callback.fragment().is_some()
            || callback.query().is_some()
        {
            return Err("invalid secure login host configuration");
        }
        let http = Client::builder()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(6))
            .build()
            .map_err(|_| "failed to initialize the HTTP transport")?;
        let key = bot_signing_key(bot_token)?;
        Ok(Self {
            http,
            start_url,
            key: Arc::new(key),
            registered_callback,
        })
    }

    #[cfg(test)]
    pub(crate) fn for_test(start_url: Url) -> Self {
        assert_eq!(start_url.host_str(), Some("127.0.0.1"));
        let mut gateway = Self::new(
            "https://nilx.one/api/v1/telegram/login/start",
            "123:TEST",
            "https://nilx.one/api/v1/telegram/login/callback".to_owned(),
        )
        .unwrap();
        gateway.start_url = start_url;
        gateway
    }

    /// Domain-separated Ed25519 signature over the timestamp, path and body.
    fn signature(&self, timestamp: u64, path: &str, body: &[u8]) -> String {
        let mut message = format!("{REQUEST_DOMAIN}\n{timestamp}\n{path}\n").into_bytes();
        message.extend_from_slice(body);
        format!(
            "t={timestamp},v2={}",
            encode_hex(self.key.sign(&message).as_ref())
        )
    }

    pub(crate) async fn post_signed(
        &self,
        path: &str,
        request: &impl Serialize,
    ) -> Result<reqwest::Response, LoginError> {
        let body = serde_json::to_vec(request).map_err(|_| LoginError::InvalidResponse)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| LoginError::Unavailable)?
            .as_secs();
        let mut url = self.start_url.clone();
        url.set_path(path);
        self.http
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(SIGNATURE_HEADER, self.signature(now, path, &body))
            .body(body)
            .send()
            .await
            .map_err(|_| LoginError::Unavailable)
    }

    /// Authenticated, read-only readiness probe; no login or Bond mutation.
    pub async fn check_authority(&self) -> Result<(), LoginError> {
        let response = self
            .post_signed("/api/v1/telegram/gateway/health", &serde_json::json!({}))
            .await?;
        if response.status() == reqwest::StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(LoginError::Unavailable)
        }
    }

    pub(crate) async fn report_live_location(
        &self,
        actor: u64,
        chat: i64,
        latitude: f64,
        longitude: f64,
        observed_at: u64,
    ) -> Result<bool, LoginError> {
        if chat <= 0 || i64::try_from(actor).ok() != Some(chat) {
            return Err(LoginError::InvalidResponse);
        }
        #[derive(Serialize)]
        struct Report {
            chat: ChatProfileRequest,
            latitude: f64,
            longitude: f64,
            observed_at: u64,
        }
        let request = Report {
            chat: ChatProfileRequest {
                version: 1,
                provider: "telegram",
                provider_actor_id: actor,
                chat_id: chat,
                section: ProfileSection::Bond,
            },
            latitude,
            longitude,
            observed_at,
        };
        let response = self.post_signed(LOCATION_PATH, &request).await?;
        match response.status() {
            reqwest::StatusCode::NO_CONTENT => Ok(true),
            reqwest::StatusCode::CONFLICT => Ok(false),
            _ => Err(LoginError::Unavailable),
        }
    }

    /// Asks Core to dress the chat's Bond or its Avaia in `model`. Core
    /// decides whether this chat may: a live session, the active client and
    /// a model from the body's own catalogue.
    pub(crate) async fn choose_avatar_model(
        &self,
        actor: u64,
        chat: i64,
        action_id: &str,
        body: AvatarBody,
        model: &str,
    ) -> Result<AvatarChoice, LoginError> {
        if chat <= 0 || i64::try_from(actor).ok() != Some(chat) || body.model(model).is_none() {
            return Err(LoginError::InvalidResponse);
        }
        #[derive(Serialize)]
        struct Choice<'a> {
            chat: ChatProfileRequest,
            action_id: &'a str,
            body: AvatarBody,
            model: &'a str,
        }
        let request = Choice {
            chat: ChatProfileRequest {
                version: 1,
                provider: "telegram",
                provider_actor_id: actor,
                chat_id: chat,
                section: ProfileSection::Bond,
            },
            action_id,
            body,
            model,
        };
        let response = self.post_signed(AVATAR_PATH, &request).await?;
        let status = response.status();
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(AvatarChoice::Stored);
        }
        if status != reqwest::StatusCode::UNAUTHORIZED && status != reqwest::StatusCode::CONFLICT {
            return Err(LoginError::Unavailable);
        }
        let refusal: serde_json::Value = response
            .json()
            .await
            .map_err(|_| LoginError::InvalidResponse)?;
        match (status, refusal["error"]["code"].as_str()) {
            (reqwest::StatusCode::UNAUTHORIZED, Some("provider_authentication_required")) => {
                Ok(AvatarChoice::SignInRequired)
            }
            (reqwest::StatusCode::CONFLICT, Some("chat_inactive")) => Ok(AvatarChoice::Inactive),
            (reqwest::StatusCode::CONFLICT, Some("avaia_unavailable")) => {
                Ok(AvatarChoice::AvaiaUnavailable)
            }
            (reqwest::StatusCode::CONFLICT, Some("activation_frozen")) => Ok(AvatarChoice::Frozen),
            _ => Err(LoginError::Unavailable),
        }
    }

    pub(crate) async fn own_profile(
        &self,
        actor: u64,
        chat: i64,
    ) -> Result<Option<BondProfile>, LoginError> {
        let profile: Option<BondProfile> =
            self.read_profile(actor, chat, ProfileSection::Bond).await?;
        if profile
            .as_ref()
            .is_some_and(|p| p.experience.authority != "client")
        {
            return Err(LoginError::InvalidResponse);
        }
        Ok(profile)
    }

    pub(crate) async fn read_profile<T: serde::de::DeserializeOwned>(
        &self,
        actor: u64,
        chat: i64,
        section: ProfileSection,
    ) -> Result<Option<T>, LoginError> {
        if chat <= 0 || i64::try_from(actor).ok() != Some(chat) {
            return Err(LoginError::InvalidResponse);
        }
        let query = ChatProfileRequest {
            version: 1,
            provider: "telegram",
            provider_actor_id: actor,
            chat_id: chat,
            section,
        };
        let mut response = self.post_signed(PROFILE_PATH, &query).await?;
        let status = response.status();
        if status != reqwest::StatusCode::UNAUTHORIZED && !status.is_success() {
            return Err(LoginError::Unavailable);
        }
        const MAX_PROFILE_BYTES: usize = 4096;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| LoginError::Unavailable)?
        {
            if chunk.len() > MAX_PROFILE_BYTES - bytes.len() {
                return Err(LoginError::InvalidResponse);
            }
            bytes.extend_from_slice(&chunk);
        }
        if status == reqwest::StatusCode::UNAUTHORIZED {
            let refusal: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| LoginError::InvalidResponse)?;
            return if refusal["error"]["code"] == "provider_authentication_required" {
                Ok(None)
            } else {
                Err(LoginError::Unavailable)
            };
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| LoginError::InvalidResponse)
    }

    /// A verified Telegram update supplies these actor/message IDs. The
    /// gateway authenticates the *bot service* and checks active-client policy.
    /// No Telegram token, password or OAuth verifier is exposed in chat.
    pub async fn start(
        &self,
        provider_actor_id: u64,
        chat_id: i64,
        message_id: i32,
    ) -> Result<Url, LoginError> {
        // Never issue a login transaction without a real Telegram message.
        if message_id <= 0 || chat_id <= 0 || i64::try_from(provider_actor_id).ok() != Some(chat_id)
        {
            return Err(LoginError::InvalidResponse);
        }
        let request = StartRequest::from_verified_update(provider_actor_id, chat_id, message_id);
        let result = self.post_signed(START_PATH, &request).await?;
        if !result.status().is_success() {
            return Err(LoginError::Unavailable);
        }
        let body = result.bytes().await.map_err(|_| LoginError::Unavailable)?;
        if body.len() > 4_096 {
            return Err(LoginError::InvalidResponse);
        }
        let response: StartResponse =
            serde_json::from_slice(&body).map_err(|_| LoginError::InvalidResponse)?;
        if !(1..=900).contains(&response.expires_in_seconds)
            || response.authorization_url.len() > 2_048
        {
            return Err(LoginError::InvalidResponse);
        }
        let url =
            Url::parse(&response.authorization_url).map_err(|_| LoginError::InvalidResponse)?;
        if !valid_ais_authorization_url(&url, &self.registered_callback) {
            return Err(LoginError::InvalidResponse);
        }
        Ok(url)
    }

    /// Claim the verified browser step of a `/login`. The bot asks right
    /// after login start until it is done: Core already proved at the
    /// callback that the identity belongs to this Telegram sender. The
    /// `login_message_id` is the message login start was bound to; Core
    /// accepts it only for the same sender and private chat, once.
    pub async fn confirm(
        &self,
        sender_id: u64,
        chat_id: i64,
        login_message_id: i32,
    ) -> Result<ChatSession, LoginError> {
        if login_message_id <= 0 || chat_id <= 0 || i64::try_from(sender_id).ok() != Some(chat_id) {
            return Err(LoginError::InvalidResponse);
        }
        let request = StartRequest::from_verified_update(sender_id, chat_id, login_message_id);
        let result = self.post_signed(CONFIRM_PATH, &request).await?;
        let status = result.status();
        let body = result.bytes().await.map_err(|_| LoginError::Unavailable)?;
        if body.len() > 4_096 {
            return Err(LoginError::InvalidResponse);
        }
        parse_confirmation(status, &body)
    }
}

fn parse_confirmation(status: reqwest::StatusCode, body: &[u8]) -> Result<ChatSession, LoginError> {
    #[derive(Deserialize)]
    struct Refusal {
        error: ErrorCode,
    }

    #[derive(Deserialize)]
    struct ErrorCode {
        code: String,
    }

    let refusal = || {
        serde_json::from_slice::<Refusal>(body)
            .ok()
            .map(|refusal| refusal.error.code)
    };
    if status == reqwest::StatusCode::NOT_FOUND
        && refusal().as_deref() == Some("login_confirmation_not_found")
    {
        return Err(LoginError::NotConfirmable);
    }
    if status == reqwest::StatusCode::GONE && refusal().as_deref() == Some("login_failed") {
        return Err(LoginError::Failed);
    }
    if !status.is_success() {
        return Err(LoginError::Unavailable);
    }
    let session: ChatSession =
        serde_json::from_slice(body).map_err(|_| LoginError::InvalidResponse)?;
    if session.profile_id.is_empty() || session.profile_id.len() > 128 {
        return Err(LoginError::InvalidResponse);
    }
    Ok(session)
}

fn param(url: &Url, key: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(name, _)| name == key);
    let first = values.next()?.1.into_owned();
    values.next().is_none().then_some(first)
}

/// Validate the *destination* before providing a Telegram link. Core/AIS still
/// own authorization and callback validation; this rejects forged gateway
/// output, redirects to foreign domains and downgraded PKCE.
#[must_use]
pub fn valid_ais_authorization_url(url: &Url, expected_callback: &str) -> bool {
    if url.scheme() != "https"
        || url.host_str() != Some("auth.aiaiaiai.org")
        || url.port_or_known_default() != Some(443)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path() != "/0x1"
        || param(url, "client_id").as_deref() != Some("0x1")
        || param(url, "response_type").as_deref() != Some("code")
        || param(url, "redirect_uri").as_deref() != Some(expected_callback)
        || param(url, "code_challenge_method").as_deref() != Some("S256")
    {
        return false;
    }
    let Some(scope) = param(url, "scope") else {
        return false;
    };
    if !scope.split_whitespace().any(|s| s == "openid") {
        return false;
    }
    let valid_token =
        |key: &str| param(url, key).is_some_and(|v| (16..=256).contains(&v.len()) && v.is_ascii());
    let valid_challenge = param(url, "code_challenge").is_some_and(|v| {
        v.len() == 43
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    valid_token("state") && valid_token("nonce") && valid_challenge
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_keeps_one_action_id_core_accepts() {
        let id = press_action_id("4382bfdwdsb323b2d9");
        assert_eq!(id.len(), 32);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
        assert_eq!(id, press_action_id("4382bfdwdsb323b2d9"));
        assert_ne!(id, press_action_id("4382bfdwdsb323b2da"));
    }

    const CALLBACK: &str = "https://nilx.one/api/v1/telegram/login/callback";
    const CHALLENGE: &str = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMN_12";

    fn link() -> Url {
        let mut url = Url::parse("https://auth.aiaiaiai.org/0x1").unwrap();
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", "0x1")
            .append_pair("redirect_uri", CALLBACK)
            .append_pair("scope", "openid pub_dress")
            .append_pair("state", "unpredictable-random-state")
            .append_pair("nonce", "unpredictable-random-nonce")
            .append_pair("code_challenge", CHALLENGE)
            .append_pair("code_challenge_method", "S256");
        url
    }

    #[test]
    fn only_full_oidc_0x1_entry_is_accepted() {
        let url = link();
        assert!(valid_ais_authorization_url(&url, CALLBACK));
        let mut foreign = url.clone();
        foreign.set_host(Some("attacker.example")).unwrap();
        assert!(!valid_ais_authorization_url(&foreign, CALLBACK));
        let mut wrong = url.clone();
        wrong.set_path("/authorize");
        assert!(!valid_ais_authorization_url(&wrong, CALLBACK));
        let mut downgraded = url.clone();
        downgraded
            .query_pairs_mut()
            .append_pair("client_id", "nilx-one");
        assert!(!valid_ais_authorization_url(&downgraded, CALLBACK));
        let mut tampered = url.clone();
        tampered.query_pairs_mut().append_pair("state", "forged");
        assert!(!valid_ais_authorization_url(&tampered, CALLBACK));
        assert!(!valid_ais_authorization_url(
            &url,
            "https://evil.example/cb"
        ));
        assert!(!valid_ais_authorization_url(
            &Url::parse("https://auth.aiaiaiai.org/0x1").unwrap(),
            CALLBACK
        ));
    }

    #[test]
    fn login_start_payload_uses_the_verified_message_not_the_panel_id() {
        let request = StartRequest::from_verified_update(42, 100, 345);
        let body = serde_json::to_value(request).unwrap();
        assert_eq!(body["version"], 1);
        assert_eq!(body["provider"], "telegram");
        assert_eq!(body["provider_actor_id"], 42);
        assert_eq!(body["chat_id"], 100);
        assert_eq!(body["message_id"], 345);
    }

    #[tokio::test]
    async fn login_start_rejects_invalid_message_id_before_network() {
        let gateway = LoginGateway::new(
            "https://example.com/api/v1/telegram/login/start",
            "123456:test-bot-token",
            CALLBACK.into(),
        )
        .unwrap();
        assert_eq!(
            gateway.start(42, 100, 0).await,
            Err(LoginError::InvalidResponse)
        );
        assert_eq!(
            gateway.start(42, 100, -1).await,
            Err(LoginError::InvalidResponse)
        );
    }

    #[test]
    fn requests_are_signed_with_the_bot_token_like_core_verifies_them() {
        let gateway = LoginGateway::new(
            "https://nilx.one/api/v1/telegram/login/start",
            "123456:test-bot-token",
            CALLBACK.into(),
        )
        .unwrap();
        assert_eq!(
            gateway_public_key("123456:test-bot-token").unwrap(),
            "635f952c2b4490eef64237b043885c1823b2d53ed48422e23a7216f7302cbf31"
        );
        // Shared deterministic v2 vector: only public verification crosses the boundary.
        assert_eq!(
            gateway.signature(1_000, START_PATH, br#"{"version":1}"#),
            "t=1000,v2=fc6771c7e61afc165ec525874bf779f3c26ef2635d040ca16200e9c1bdbd30b7a3aab5944c512e662d19774dab0a58d9fb0dba2917cc3ffb1d14af2d6e883d05"
        );
        assert_ne!(
            gateway.signature(1_000, CONFIRM_PATH, br#"{"version":1}"#),
            gateway.signature(1_000, START_PATH, br#"{"version":1}"#)
        );
        // Only the HTTPS login endpoint itself: no plain HTTP, whatever the
        // host name, no explicit port, no credentials, query or other path.
        for refused in [
            "http://nilxone-login-host:8080/api/v1/telegram/login/start",
            "http://nilxone-login-host/api/v1/telegram/login/start",
            "http://localhost/api/v1/telegram/login/start",
            "http://127.0.0.1/api/v1/telegram/login/start",
            "http://nilx.one/api/v1/telegram/login/start",
            "https://nilx.one:8443/api/v1/telegram/login/start",
            "https://user@nilx.one/api/v1/telegram/login/start",
            "https://nilx.one/api/v1/telegram/login/start?x=1",
            "https://nilx.one/api/v1/telegram/login/confirm",
            "ftp://nilx.one/api/v1/telegram/login/start",
        ] {
            assert!(
                LoginGateway::new(refused, "123456:test-bot-token", CALLBACK.into()).is_err(),
                "{refused}"
            );
        }
    }

    #[test]
    fn rejects_browser_callback_for_telegram_login() {
        assert!(
            LoginGateway::new(
                "https://example.com/api/v1/telegram/login/start",
                "123456:test-bot-token",
                "https://nilx.one/auth/callback".into()
            )
            .is_err()
        );
    }

    #[test]
    fn refuses_untrusted_gateway_config() {
        assert!(
            LoginGateway::new(
                "http://example.com/api/v1/telegram/login/start",
                "123456:test-bot-token",
                CALLBACK.into()
            )
            .is_err()
        );
        assert!(
            LoginGateway::new(
                "https://example.com/api/v1/telegram/login/start",
                "not-a-bot-token",
                CALLBACK.into()
            )
            .is_err()
        );
        assert!(
            LoginGateway::new(
                "https://example.com/api/v1/telegram/login/start",
                "123456:test-bot-token",
                CALLBACK.into()
            )
            .is_ok()
        );
    }

    #[tokio::test]
    async fn confirm_rejects_another_chat_before_network() {
        let gateway = LoginGateway::new(
            "https://example.com/api/v1/telegram/login/start",
            "123456:test-bot-token",
            CALLBACK.into(),
        )
        .unwrap();
        for (sender, chat, message) in [(42, 43, 7), (42, 42, 0), (0, 0, 7)] {
            assert_eq!(
                gateway.confirm(sender, chat, message).await,
                Err(LoginError::InvalidResponse)
            );
        }
    }

    #[test]
    fn confirmation_distinguishes_a_missing_attempt_from_a_missing_route() {
        let status = reqwest::StatusCode::NOT_FOUND;
        assert_eq!(
            parse_confirmation(
                status,
                br#"{"error":{"code":"login_confirmation_not_found"}}"#
            ),
            Err(LoginError::NotConfirmable)
        );
        assert_eq!(
            parse_confirmation(
                reqwest::StatusCode::GONE,
                br#"{"error":{"code":"login_failed"}}"#
            ),
            Err(LoginError::Failed)
        );
        assert_eq!(
            parse_confirmation(reqwest::StatusCode::GONE, b"gone"),
            Err(LoginError::Unavailable)
        );
        assert_eq!(
            parse_confirmation(status, b"not found"),
            Err(LoginError::Unavailable)
        );
    }

    #[test]
    fn chat_session_projection_never_accepts_a_token() {
        let session: ChatSession =
            serde_json::from_str(r#"{"profile_id":"p","pub_dress":"0x0sky","active":false}"#)
                .unwrap();
        assert!(!session.active);
        assert!(
            serde_json::from_str::<ChatSession>(
                r#"{"profile_id":"p","pub_dress":null,"active":true,"token":"t"}"#
            )
            .is_err()
        );
    }
}
