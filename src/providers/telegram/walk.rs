// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

use super::*;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Status {
    routes: Vec<String>,
    checkpoint: Option<Checkpoint>,
    superseded: Option<String>,
}

#[derive(Deserialize)]
struct Checkpoint {
    run_id: String,
    remaining_mm: u32,
    remaining_ms: u64,
    arrived: bool,
    stopped: bool,
}

pub(super) fn choice(panel: &Panel, data: &str) -> Option<Value> {
    panel
        .last_view
        .as_ref()?
        .rows
        .iter()
        .flatten()
        .find_map(|b| {
            if let Button::Walk(_, index, command) = b
                && data == format!("walk:{}:{index}", panel.revision)
            {
                return Some(command.clone());
            }
            None
        })
}

fn render(status: Status) -> View {
    let mut rows = vec![vec![Button::Walk(
        "Оновити".into(),
        0,
        json!({"kind": "read"}),
    )]];
    let mut text = match &status.checkpoint {
        None => "Маршрут ще не обрано.".to_owned(),
        Some(c) if c.arrived => "Avaia дійшла до кінця маршруту.".to_owned(),
        Some(c) if c.stopped => "Avaia зупинена.".to_owned(),
        Some(c) => {
            rows.push(vec![Button::Walk(
                "Зупинити".into(),
                1,
                json!({"kind": "stop", "run_id": c.run_id}),
            )]);
            format!(
                "За останнім записом залишилося {} м · {} с руху.",
                c.remaining_mm.div_ceil(1000),
                c.remaining_ms.div_ceil(1000)
            )
        }
    };
    if status.routes.is_empty() {
        text.push_str("\nНемає доступних маршрутів.");
    } else {
        text.push_str("\nРух триватиме й зі згорнутим чатом до зупинки або прибуття.");
        let previous = status.checkpoint.map(|c| c.run_id).or(status.superseded);
        for (index, route) in status.routes.into_iter().take(12).enumerate() {
            rows.push(vec![Button::Walk(
                format!("Іти · {}", route.replace('_', " ")),
                index + 2,
                json!({"kind": "start", "route": route, "previous": previous}),
            )]);
        }
    }
    rows.push(vec![Button::Navigate("До Avaia", Screen::Avaia)]);
    View {
        text: format!("0x1 · Маршрут Avaia\n\n{text}"),
        rows,
    }
}

async fn request(host: &LoginGateway, chat: i64, command: Value) -> Result<View, LoginError> {
    let body = json!({
        "chat": {"version": 1, "provider": "telegram", "provider_actor_id": chat, "chat_id": chat},
        "command": command,
    });
    let response = host.post_signed("/api/v1/telegram/walk", &body).await?;
    if response.status() == reqwest::StatusCode::OK {
        return response
            .json::<Status>()
            .await
            .map(render)
            .map_err(|_| LoginError::InvalidResponse);
    }
    let reason = response.json::<Value>().await.unwrap_or_default();
    let message = match reason["error"]["code"].as_str() {
        Some("sign_in") => "Спершу увійди через /login.",
        Some("inactive") => "Передай активність Telegram.",
        Some("activation_frozen") => "Триває передача активності.",
        Some("no_position") => "Потрібна налаштована Avaia зі збереженою позицією.",
        Some("stale_run") => "Маршрут або початкова позиція змінилися. Онови /walk.",
        _ => return Err(LoginError::Unavailable),
    };
    Ok(View {
        text: message.into(),
        rows: vec![vec![Button::Navigate("До Avaia", Screen::Avaia)]],
    })
}

pub(super) async fn show(
    bot: &Bot,
    state: &SharedUi,
    chat: ChatId,
    revision: u64,
    login: Option<&LoginGateway>,
    command: Value,
) -> ResponseResult<bool> {
    let result = match login {
        Some(host) if chat.0 > 0 => request(host, chat.0, command).await,
        _ => Err(LoginError::Unavailable),
    };
    let mut store = state.lock().await;
    if !store.panels.get(&chat.0).is_some_and(|panel| {
        panel.revision == revision && !panel.missing && !panel.creation_pending
    }) {
        return Ok(false);
    }
    let view = result.unwrap_or_else(|_| View {
        text: "Стан маршруту не підтверджено. Перевір /walk.".into(),
        rows: vec![vec![Button::Navigate("До Avaia", Screen::Avaia)]],
    });
    let keyboard = markup(&view, revision.saturating_add(1));
    edit_view(bot, &mut store, chat, Screen::Avaia, None, view, keyboard).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_controls_to_shown_run() {
        let view = render(Status {
            routes: vec!["gate".into()],
            superseded: None,
            checkpoint: Some(Checkpoint {
                run_id: "previous".into(),
                remaining_mm: 1201,
                remaining_ms: 999,
                arrived: false,
                stopped: false,
            }),
        });
        assert!(view.text.contains("2 м · 1 с"));
        let Button::Walk(_, _, stop) = &view.rows[1][0] else {
            panic!();
        };
        assert_eq!(stop["run_id"], "previous");
        let Button::Walk(_, _, start) = &view.rows[2][0] else {
            panic!();
        };
        assert_eq!(start["previous"], "previous");
        assert_eq!(start["route"], "gate");
    }
}
