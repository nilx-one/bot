// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

//! Sign-in attempts in the chat (nilx-one/core `docs/bot-notifications.md`).
//!
//! While the chat is the Bond's active client, Core queues what the chat
//! must hear when another device tries to sign in: the attempt itself
//! (`activation_requested`) and, when nobody answered within fifteen
//! minutes, the missed attempt (`sign_in_attempt_missed`). The bot words
//! both as every other client does: "a sign-in attempt from {device},
//! {place} was noticed", with "not you?" leading to the identity service's
//! password change. An open attempt also gets approve and decline; a missed
//! one, "it was me", which only removes the message.
//!
//! Core decides; the bot only delivers, forwards the press and acknowledges.

use std::time::Duration;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use teloxide::{
    ApiError, RequestError,
    prelude::*,
    types::{CallbackQuery, InlineKeyboardButton, InlineKeyboardMarkup},
};
use url::Url;

use crate::login::{LoginError, LoginGateway, PASSWORD_CHANGE_URL};

// Strict typed mirrors of nilxone_api::bot_notifications and the chat
// activation answer of nilxone_api::bot_login.
const PULL_PATH: &str = "/api/v1/telegram/notifications/pull";
const ACK_PATH: &str = "/api/v1/telegram/notifications/ack";
const ANSWER_PATH: &str = "/api/v1/telegram/activation/answer";
const WIRE_VERSION: u8 = 1;
const BATCH: usize = 20;
const MAX_REPLY_BYTES: usize = 64 * 1024;
const LABEL_MAX_BYTES: usize = 80;
const IDLE_PAUSE: Duration = Duration::from_secs(5);
const ERROR_PAUSE: Duration = Duration::from_secs(30);
/// Callback data prefix of this module's buttons.
pub(super) const CALLBACK_PREFIX: &str = "sa:";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    ActivationRequested,
    SignInAttemptMissed,
    Find,
    Orb,
    Landmark,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notification {
    id: u64,
    provider_actor_id: u64,
    kind: Kind,
    #[allow(dead_code)]
    rarity: Option<String>,
    label: Option<String>,
    #[serde(default)]
    place: Option<String>,
    request_id: Option<String>,
    #[allow(dead_code)]
    created_at: u64,
}

#[derive(Serialize)]
struct Pull {
    version: u8,
    limit: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pulled {
    notifications: Vec<Notification>,
}

#[derive(Serialize)]
struct Ack<'a> {
    version: u8,
    ids: &'a [u64],
}

#[derive(Serialize)]
struct Answer<'a> {
    version: u8,
    provider: &'static str,
    provider_actor_id: u64,
    chat_id: i64,
    request_id: &'a str,
    approve: bool,
}

/// What a button asks for.
#[derive(Debug, Eq, PartialEq)]
enum Press<'a> {
    Answer { approve: bool, request_id: &'a str },
    ItWasMe,
}

fn valid_request_id(value: &str) -> bool {
    value.len() == 32
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn parse_press(data: &str) -> Option<Press<'_>> {
    let rest = data.strip_prefix(CALLBACK_PREFIX)?;
    if rest == "me" {
        return Some(Press::ItWasMe);
    }
    let (decision, request_id) = rest.split_once(':')?;
    if !valid_request_id(request_id) {
        return None;
    }
    let approve = match decision {
        "y" => true,
        "n" => false,
        _ => return None,
    };
    Some(Press::Answer {
        approve,
        request_id,
    })
}

/// A label or place as the chat shows it: bounded, one line, never markup
/// (messages go as plain text).
fn shown(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| {
        !value.is_empty() && value.len() <= LABEL_MAX_BYTES && !value.chars().any(char::is_control)
    })
}

/// "з {device}, {place}", or the device alone when the place is unknown.
fn origin(label: Option<&str>, place: Option<&str>) -> String {
    let device = shown(label).unwrap_or("іншого пристрою");
    match shown(place) {
        Some(place) => format!("{device} — {place}"),
        None => format!("{device} — місто невідоме"),
    }
}

fn not_you() -> InlineKeyboardButton {
    InlineKeyboardButton::url(
        "Це не ви? Змінити пароль",
        Url::parse(PASSWORD_CHANGE_URL).expect("the password change URL is valid"),
    )
}

/// The message and buttons for one notification, or `None` for one this
/// module does not word.
fn render(notification: &Notification) -> Option<(ChatId, String, InlineKeyboardMarkup)> {
    let actor = i64::try_from(notification.provider_actor_id)
        .ok()
        .filter(|id| *id > 0)?;
    let from = origin(notification.label.as_deref(), notification.place.as_deref());
    let (text, rows) = match notification.kind {
        Kind::ActivationRequested => {
            let request_id = notification
                .request_id
                .as_deref()
                .filter(|id| valid_request_id(id))?;
            (
                format!(
                    "Було помічено спробу увійти з {from}.\n\nПідтвердьте лише власний вхід. Для нативного застосунку це перенесе гру. Відповісти можна протягом 15 хвилин."
                ),
                vec![
                    vec![
                        InlineKeyboardButton::callback(
                            "Дозволити",
                            format!("{CALLBACK_PREFIX}y:{request_id}"),
                        ),
                        InlineKeyboardButton::callback(
                            "Відхилити",
                            format!("{CALLBACK_PREFIX}n:{request_id}"),
                        ),
                    ],
                    vec![not_you()],
                ],
            )
        }
        Kind::SignInAttemptMissed => (
            format!("Було помічено спробу увійти з {from}. Ви не відповіли протягом 15 хвилин."),
            vec![
                vec![InlineKeyboardButton::callback(
                    "Це я",
                    format!("{CALLBACK_PREFIX}me"),
                )],
                vec![not_you()],
            ],
        ),
        Kind::Find | Kind::Orb | Kind::Landmark => return None,
    };
    Some((ChatId(actor), text, InlineKeyboardMarkup::new(rows)))
}

async fn call<T: DeserializeOwned>(
    gateway: &LoginGateway,
    path: &str,
    request: &impl Serialize,
) -> Result<T, LoginError> {
    let mut response = gateway.post_signed(path, request).await?;
    if !response.status().is_success() {
        return Err(LoginError::Unavailable);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| LoginError::Unavailable)?
    {
        if chunk.len() > MAX_REPLY_BYTES - body.len() {
            return Err(LoginError::InvalidResponse);
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| LoginError::InvalidResponse)
}

/// Pulls, delivers and acknowledges, forever. Delivery is at least once: a
/// send whose acknowledgement was lost is sent again on the next pull.
/// Kinds this module does not word stay queued for their own adapter and
/// lapse after Core's day. No content or recipient is logged.
pub async fn run(bot: Bot, gateway: LoginGateway) {
    let mut pause = IDLE_PAUSE;
    loop {
        tokio::time::sleep(pause).await;
        let pulled: Pulled = match call(
            &gateway,
            PULL_PATH,
            &Pull {
                version: WIRE_VERSION,
                limit: BATCH,
            },
        )
        .await
        {
            Ok(pulled) => pulled,
            Err(_) => {
                tracing::warn!("sign-in attempt notifications unavailable");
                pause = ERROR_PAUSE;
                continue;
            }
        };
        pause = IDLE_PAUSE;
        let mut delivered = Vec::new();
        for notification in pulled.notifications.iter().take(BATCH) {
            let Some((chat, text, markup)) = render(notification) else {
                continue;
            };
            match bot.send_message(chat, text).reply_markup(markup).await {
                Ok(_) => delivered.push(notification.id),
                // The person blocked the bot or never started it: nobody
                // will hear it, so it leaves the queue.
                Err(RequestError::Api(ApiError::BotBlocked | ApiError::ChatNotFound)) => {
                    delivered.push(notification.id);
                }
                Err(_) => tracing::warn!("sign-in attempt notification send did not confirm"),
            }
        }
        if !delivered.is_empty()
            && call::<serde_json::Value>(
                &gateway,
                ACK_PATH,
                &Ack {
                    version: WIRE_VERSION,
                    ids: &delivered,
                },
            )
            .await
            .is_err()
        {
            tracing::warn!("sign-in attempt notifications not acknowledged");
        }
    }
}

#[derive(Deserialize)]
struct AnsweredState {
    state: String,
    active: bool,
}

/// What became of a press on Дозволити / Відхилити.
#[derive(Debug, Eq, PartialEq)]
enum Answered {
    /// Core answered with the chat's state.
    State { state: String, active: bool },
    /// Core refused: no session (401), no such request (404), or it is over
    /// or at another step (409). The question is settled either way.
    Refused,
    /// No answer, or Core could not answer (5xx, 429). The question stays.
    Unavailable,
}

/// Reads the answer route's status before its body: a refusal and an outage
/// are different things to show.
fn read_answer(status: reqwest::StatusCode, body: &[u8]) -> Answered {
    if status.is_success() {
        return serde_json::from_slice::<AnsweredState>(body).map_or(
            Answered::Unavailable,
            |answer| Answered::State {
                state: answer.state,
                active: answer.active,
            },
        );
    }
    if status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS {
        Answered::Refused
    } else {
        Answered::Unavailable
    }
}

async fn send_answer(gateway: &LoginGateway, answer: &Answer<'_>) -> Answered {
    let Ok(mut response) = gateway.post_signed(ANSWER_PATH, answer).await else {
        return Answered::Unavailable;
    };
    let status = response.status();
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_REPLY_BYTES - body.len() => {
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            _ => return Answered::Unavailable,
        }
    }
    read_answer(status, &body)
}

/// The alert, whether the question is settled, and whether this chat is the
/// active client afterwards when Core said so.
fn outcome(approve: bool, answered: &Answered) -> (&'static str, bool, Option<bool>) {
    match answered {
        Answered::State { state, active } if approve && state == "active_elsewhere" => (
            "Дозволено: гра продовжиться на тому пристрої.",
            true,
            Some(*active),
        ),
        Answered::State { state, active }
            if approve && *active && state == "authenticated_active" =>
        {
            (
                "Запит оброблено. Цей чат залишається активним.",
                true,
                Some(true),
            )
        }
        Answered::State { active, .. } if approve => ("Запит уже не чинний.", true, Some(*active)),
        Answered::State { active, .. } => (
            "Відхилено. Якщо це були не ви, змініть пароль.",
            true,
            Some(*active),
        ),
        // It ran out, was answered elsewhere, or the chat signed out.
        Answered::Refused => ("Запит уже не чинний.", true, None),
        Answered::Unavailable => ("Сервіс тимчасово недоступний.", false, None),
    }
}

/// A press on one of this module's buttons, from the chat's own sender.
/// Answers whether this chat is the active client afterwards, as Core said,
/// so the caller updates the chat's panel projection; `None` when Core said
/// nothing about it.
pub(super) async fn handle_callback(
    bot: &Bot,
    query: &CallbackQuery,
    gateway: Option<&LoginGateway>,
) -> ResponseResult<Option<bool>> {
    let Some(message) = query.message.as_ref().and_then(|m| m.regular_message()) else {
        bot.answer_callback_query(query.id.clone()).await?;
        return Ok(None);
    };
    let chat = message.chat.id;
    let actor = query.from.id.0;
    let own_chat = message.chat.is_private()
        && !query.from.is_bot
        && chat.0 > 0
        && i64::try_from(actor).ok() == Some(chat.0);
    let press = query.data.as_deref().and_then(parse_press);
    let (true, Some(press)) = (own_chat, press) else {
        bot.answer_callback_query(query.id.clone()).await?;
        return Ok(None);
    };
    let (approve, request_id) = match press {
        Press::ItWasMe => {
            bot.answer_callback_query(query.id.clone()).await?;
            if bot.delete_message(chat, message.id).await.is_err() {
                let _ = bot.edit_message_reply_markup(chat, message.id).await;
            }
            return Ok(None);
        }
        Press::Answer {
            approve,
            request_id,
        } => (approve, request_id),
    };
    let Some(gateway) = gateway else {
        bot.answer_callback_query(query.id.clone())
            .text("Сервіс тимчасово недоступний.")
            .await?;
        return Ok(None);
    };
    let answer = Answer {
        version: WIRE_VERSION,
        provider: "telegram",
        provider_actor_id: actor,
        chat_id: chat.0,
        request_id,
        approve,
    };
    let answered = send_answer(gateway, &answer).await;
    let (alert, settled, now_active) = outcome(approve, &answered);
    bot.answer_callback_query(query.id.clone())
        .text(alert)
        .show_alert(true)
        .await?;
    if settled {
        // The question is answered; "not you?" stays.
        let markup = InlineKeyboardMarkup::new(vec![vec![not_you()]]);
        match bot
            .edit_message_reply_markup(chat, message.id)
            .reply_markup(markup)
            .await
        {
            Ok(_) | Err(RequestError::Api(ApiError::MessageNotModified)) => {}
            Err(_) => tracing::warn!("sign-in attempt message refresh failed"),
        }
    }
    Ok(now_active)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn notification(kind: Kind, place: Option<&str>) -> Notification {
        Notification {
            id: 7,
            provider_actor_id: 42,
            kind,
            rarity: None,
            label: Some("Mac · Safari".into()),
            place: place.map(Into::into),
            request_id: Some(ID.into()),
            created_at: 1,
        }
    }

    fn buttons(markup: &InlineKeyboardMarkup) -> Vec<String> {
        serde_json::to_value(markup).unwrap()["inline_keyboard"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|row| row.as_array().unwrap().clone())
            .map(|button| {
                let value = button
                    .get("callback_data")
                    .or_else(|| button.get("url"))
                    .unwrap();
                format!(
                    "{}={}",
                    button["text"].as_str().unwrap(),
                    value.as_str().unwrap()
                )
            })
            .collect()
    }

    #[test]
    fn an_open_attempt_offers_approve_decline_and_not_you() {
        let (chat, text, markup) =
            render(&notification(Kind::ActivationRequested, Some("Kyiv, UA"))).unwrap();
        assert_eq!(chat, ChatId(42));
        assert!(text.starts_with("Було помічено спробу увійти з Mac · Safari — Kyiv, UA."));
        assert_eq!(
            buttons(&markup),
            [
                format!("Дозволити=sa:y:{ID}"),
                format!("Відхилити=sa:n:{ID}"),
                format!("Це не ви? Змінити пароль={PASSWORD_CHANGE_URL}"),
            ]
        );
    }

    #[test]
    fn a_missed_attempt_says_the_same_and_offers_it_was_me() {
        let (_, text, markup) = render(&notification(Kind::SignInAttemptMissed, None)).unwrap();
        assert_eq!(
            text,
            "Було помічено спробу увійти з Mac · Safari — місто невідоме. Ви не відповіли протягом 15 хвилин."
        );
        assert_eq!(
            buttons(&markup),
            [
                "Це я=sa:me".to_owned(),
                format!("Це не ви? Змінити пароль={PASSWORD_CHANGE_URL}"),
            ]
        );
    }

    #[test]
    fn only_well_formed_attempts_are_worded() {
        assert!(render(&notification(Kind::Find, None)).is_none());
        let mut bad = notification(Kind::ActivationRequested, None);
        bad.request_id = Some("short".into());
        assert!(render(&bad).is_none());
        let mut nobody = notification(Kind::SignInAttemptMissed, None);
        nobody.provider_actor_id = 0;
        assert!(render(&nobody).is_none());
        // A label that is not one line is not shown.
        assert_eq!(
            origin(Some("Mac\nSafari"), Some("Kyiv")),
            "іншого пристрою — Kyiv"
        );
    }

    #[test]
    fn a_refusal_settles_and_an_outage_keeps_the_question() {
        use reqwest::StatusCode;
        let approved = read_answer(
            StatusCode::OK,
            br#"{"state":"active_elsewhere","active":false,"may_act":false}"#,
        );
        assert_eq!(
            approved,
            Answered::State {
                state: "active_elsewhere".into(),
                active: false
            }
        );
        // Core moved the active client: the chat's projection follows it.
        assert_eq!(
            outcome(true, &approved),
            (
                "Дозволено: гра продовжиться на тому пристрої.",
                true,
                Some(false)
            )
        );
        let joined = read_answer(
            StatusCode::OK,
            br#"{"state":"authenticated_active","active":true}"#,
        );
        assert_eq!(outcome(true, &joined).2, Some(true));
        assert_ne!(outcome(true, &joined).0, "Запит уже не чинний.");
        for refused in [
            StatusCode::UNAUTHORIZED,
            StatusCode::NOT_FOUND,
            StatusCode::CONFLICT,
        ] {
            let answer = read_answer(refused, br#"{"error":{"code":"activation_step_refused"}}"#);
            assert_eq!(answer, Answered::Refused, "{refused}");
            assert_eq!(outcome(true, &answer), ("Запит уже не чинний.", true, None));
        }
        for down in [
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::TOO_MANY_REQUESTS,
        ] {
            let answer = read_answer(down, b"");
            assert_eq!(answer, Answered::Unavailable, "{down}");
            assert!(!outcome(false, &answer).1, "the buttons stay");
        }
        assert_eq!(
            read_answer(StatusCode::OK, b"not json"),
            Answered::Unavailable
        );
    }

    #[test]
    fn presses_are_strict() {
        assert_eq!(
            parse_press(&format!("sa:y:{ID}")),
            Some(Press::Answer {
                approve: true,
                request_id: ID
            })
        );
        assert_eq!(
            parse_press(&format!("sa:n:{ID}")),
            Some(Press::Answer {
                approve: false,
                request_id: ID
            })
        );
        assert_eq!(parse_press("sa:me"), Some(Press::ItWasMe));
        for refused in ["sa:x:{ID}", "sa:y:ABC", "ar:y:0123", "sa:", "sa:me:1"] {
            assert_eq!(parse_press(refused), None, "{refused}");
        }
        // Telegram limits callback data to 64 bytes.
        assert!(format!("sa:y:{ID}").len() <= 64);
    }

    #[test]
    fn wire_matches_core() {
        let pulled: Pulled = serde_json::from_str(&format!(
            r#"{{"notifications":[{{"id":1,"provider_actor_id":42,"kind":"sign_in_attempt_missed","rarity":null,"label":"Mac","place":"Kyiv, UA","request_id":"{ID}","created_at":5}}]}}"#
        ))
        .unwrap();
        assert_eq!(pulled.notifications[0].kind, Kind::SignInAttemptMissed);
        // An older Core sends no place.
        let older: Pulled = serde_json::from_str(&format!(
            r#"{{"notifications":[{{"id":1,"provider_actor_id":42,"kind":"activation_requested","rarity":null,"label":"Mac","request_id":"{ID}","created_at":5}}]}}"#
        ))
        .unwrap();
        assert_eq!(older.notifications[0].place, None);
        assert_eq!(
            serde_json::to_value(Answer {
                version: 1,
                provider: "telegram",
                provider_actor_id: 42,
                chat_id: 42,
                request_id: ID,
                approve: true,
            })
            .unwrap(),
            serde_json::json!({"version":1,"provider":"telegram","provider_actor_id":42,"chat_id":42,"request_id":ID,"approve":true})
        );
        assert_eq!(
            serde_json::to_value(Ack {
                version: 1,
                ids: &[1, 2]
            })
            .unwrap(),
            serde_json::json!({"version":1,"ids":[1,2]})
        );
        const { assert!(BATCH <= 50) };
    }
}
