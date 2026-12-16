// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

//! Telegram panel *presentation* state. Never persist AIS credentials,
//! product-session truth, inventory, Bond identity or xPing state here.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::login::{AvatarBody, ChatSession};

const MAX_TRACKED_MESSAGES: usize = 96;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Screen {
    Home,
    Login,
    MiniApp,
    Subscription,
    Bond,
    Avaia,
    Inventory,
    Travel,
    MarketPoints,
    Organizations,
    Help,
    Unavailable,
    /// A confirm press from a panel sent before the bot claimed logins by
    /// itself. Kept so old buttons still answer.
    ConfirmLogin,
    /// The browser step failed or the login expired.
    LoginFailed,
    /// Core opened this chat's own product session.
    SignedIn,
    /// The Bond's 3D model picker.
    BondModel,
    /// The Avaia's 3D model picker.
    AvaiaModel,
}

impl Screen {
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Login => "login",
            Self::MiniApp => "mini_app",
            Self::Subscription => "subscription",
            Self::Bond => "bond",
            Self::Avaia => "avaia",
            Self::Inventory => "inventory",
            Self::Travel => "travel",
            Self::MarketPoints => "market_points",
            Self::Organizations => "organizations",
            Self::Help => "help",
            Self::Unavailable => "unavailable",
            Self::ConfirmLogin => "confirm_login",
            Self::LoginFailed => "login_failed",
            Self::SignedIn => "signed_in",
            Self::BondModel => "bond_model",
            Self::AvaiaModel => "avaia_model",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "home" => Some(Self::Home),
            "login" => Some(Self::Login),
            "mini_app" => Some(Self::MiniApp),
            "subscription" => Some(Self::Subscription),
            "bond" => Some(Self::Bond),
            "avaia" => Some(Self::Avaia),
            "inventory" => Some(Self::Inventory),
            "travel" => Some(Self::Travel),
            "market_points" => Some(Self::MarketPoints),
            "organizations" => Some(Self::Organizations),
            "help" => Some(Self::Help),
            "confirm_login" => Some(Self::ConfirmLogin),
            "login_failed" => Some(Self::LoginFailed),
            "signed_in" => Some(Self::SignedIn),
            "bond_model" => Some(Self::BondModel),
            "avaia_model" => Some(Self::AvaiaModel),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Button {
    Walk(String, usize, serde_json::Value),
    Navigate(&'static str, Screen),
    OpenUrl(&'static str, Url),
    /// The AIS sign-in page, opened inside Telegram as a Mini App so the
    /// page carries Telegram's proof of the sender. Not the game Mini App.
    OpenLoginPage(&'static str, Url),
    OpenMiniApp,
    /// Asks Core to dress the body in a model of its own catalogue.
    ChooseModel(&'static str, AvatarBody, &'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub text: String,
    pub rows: Vec<Vec<Button>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Panel {
    pub owner_id: u64,
    pub message_id: i32,
    pub revision: u64,
    pub screen: Screen,
    #[serde(default)]
    pub tracked_messages: Vec<i32>,
    /// Authorization URL is ephemeral and MUST NOT be persisted.
    #[serde(skip)]
    pub login_url: Option<Url>,
    /// The message login start was bound to; confirm names it to Core.
    /// Ephemeral: after a restart the owner sends /login again.
    #[serde(skip)]
    pub login_message_id: Option<i32>,
    /// Core's display projection of this chat's session. Not persisted and
    /// not authority: Core decides again on every request.
    #[serde(skip)]
    pub chat_session: Option<ChatSession>,
    /// Only a definite provider "message not found" sets this bit.
    #[serde(default)]
    pub missing: bool,
    /// A send with unknown outcome must not be blindly retried.
    #[serde(default)]
    pub creation_pending: bool,
    /// The last accepted command and the last finished command with no result.
    #[serde(default)]
    latest_command: Option<i32>,
    #[serde(default)]
    unanswered_command: Option<i32>,
    /// Optional location feedback, separate from the one main panel.
    #[serde(default)]
    pub location_status_id: Option<i32>,
    /// Rendered presentation is not persisted (login URLs can be embedded).
    #[serde(skip)]
    pub last_view: Option<View>,
}

impl Panel {
    #[must_use]
    pub fn new(owner_id: u64, message_id: i32) -> Self {
        Self {
            owner_id,
            message_id,
            revision: 0,
            screen: Screen::Home,
            tracked_messages: Vec::new(),
            login_url: None,
            login_message_id: None,
            chat_session: None,
            missing: false,
            creation_pending: false,
            latest_command: None,
            unanswered_command: None,
            location_status_id: None,
            last_view: None,
        }
    }

    /// Returns the prior unanswered command, if any. A replay or a late
    /// delivery from before the newest accepted command cannot replace it.
    pub fn accept_command(&mut self, id: i32) -> Option<Option<i32>> {
        if !self.is_new_command(id) {
            return None;
        }
        self.latest_command = Some(id);
        Some(self.unanswered_command.take())
    }

    #[must_use]
    pub fn is_new_command(&self, id: i32) -> bool {
        id > 0 && self.latest_command.is_none_or(|latest| id > latest)
    }

    pub fn finish_command(&mut self, id: i32, showed_result: bool) {
        if self.latest_command == Some(id) {
            self.unanswered_command = (!showed_result).then_some(id);
        }
    }

    pub fn track(&mut self, message_id: i32) {
        if message_id != self.message_id && !self.tracked_messages.contains(&message_id) {
            self.tracked_messages.push(message_id);
            if self.tracked_messages.len() > MAX_TRACKED_MESSAGES {
                self.tracked_messages.remove(0);
            }
        }
    }

    /// Only a callback originating from the current panel and UI revision
    /// can select a screen. No callback can authenticate or mutate Core.
    #[must_use]
    pub fn callback_target(
        &self,
        requester_id: u64,
        message_id: i32,
        data: &str,
    ) -> Option<Screen> {
        if self.missing
            || self.creation_pending
            || requester_id != self.owner_id
            || message_id != self.message_id
        {
            return None;
        }
        let mut fields = data.split(':');
        if fields.next()? != "ui" {
            return None;
        }
        let rev = fields.next()?.parse::<u64>().ok()?;
        let destination = Screen::from_key(fields.next()?)?;
        (fields.next().is_none() && rev == self.revision).then_some(destination)
    }

    /// The 3D model a press from the current panel and revision asks for:
    /// `ui:{rev}:model:{body}:{id}`, with an id from the body's catalogue.
    /// The bot only forwards it; Core decides whether this chat may.
    #[must_use]
    pub fn model_choice(
        &self,
        requester_id: u64,
        message_id: i32,
        data: &str,
    ) -> Option<(AvatarBody, &'static str)> {
        if self.missing
            || self.creation_pending
            || requester_id != self.owner_id
            || message_id != self.message_id
        {
            return None;
        }
        let mut fields = data.split(':');
        if fields.next()? != "ui" {
            return None;
        }
        let rev = fields.next()?.parse::<u64>().ok()?;
        if fields.next()? != "model" {
            return None;
        }
        let body = AvatarBody::from_key(fields.next()?)?;
        let (model, _) = body.model(fields.next()?)?;
        (fields.next().is_none() && rev == self.revision).then_some((body, model))
    }

    /// The caller updates the local panel only after Telegram accepted the edit.
    pub fn change_screen(&mut self, screen: Screen, login_url: Option<Url>) {
        self.screen = screen;
        self.login_url = login_url;
        self.revision = self.revision.saturating_add(1);
    }

    fn signed_in_text(&self) -> String {
        let Some(session) = &self.chat_session else {
            return "Сесію чату не знайдено. Надішли /login.".to_owned();
        };
        let bond = session
            .pub_dress
            .as_deref()
            .unwrap_or("без публічної адреси");
        let activity = if session.active {
            "Цей чат — активний клієнт 0x1."
        } else {
            "Активний інший твій клієнт (Mini App або браузер). Чат увійшов, але змінювати гру зможе після передачі активності."
        };
        format!("Bond: {bond}\n{activity}")
    }

    /// A *trusted* Core authentication-completion handler may use these IDs
    /// for best-effort cleanup before publishing a new pinned panel.
    /// Old messages, unobserved history and Telegram deletion failures remain.
    #[must_use]
    pub fn cleanup_candidates(&self) -> Vec<i32> {
        let mut ids = self.tracked_messages.clone();
        ids.push(self.message_id);
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    #[must_use]
    pub fn view_for(&self, screen: Screen, login_url: Option<&Url>, revision: u64) -> View {
        let signed_in = self.signed_in_text();
        let (title, description) = match screen {
            Screen::Home => (
                "0x1 · Text",
                "Текстовий клієнт 0x1.\nОберіть розділ. Дані Bond, Avaia та інвентар показує Core після входу через /login (aiaiaiai AIS).",
            ),
            Screen::Login => (
                "0x1 · AIS",
                if login_url.is_some() {
                    "Натисніть «Увійти»: вхід через AIS відкриється всередині Telegram і сам закриється. Щойно він завершиться, тут зʼявиться «Увійшли»."
                } else {
                    "AIS-авторизація недоступна або потребує нового посилання. Натисніть «Отримати посилання»."
                },
            ),
            Screen::MiniApp => (
                "0x1 · Telegram Mini App",
                "Відкрийте 0x1 у Telegram. Mini App і цей чат — один клієнт: відкриття нічого не питає й не забирає активність. Підтвердження потрібне лише тоді, коли гру переносять на пристрій із власним ключем; такий запит приходить сюди окремим повідомленням.",
            ),
            Screen::Subscription => (
                "0x1 · Підписка",
                "Підписка недоступна: немає авторизованої проєкції Core Gateway.\nБот не визначає статус або термін дії підписки самостійно.",
            ),
            Screen::Bond => (
                "0x1 · Bond",
                "Не вдалося отримати профіль Bond. Спробуй /bond ще раз.",
            ),
            Screen::Avaia => (
                "0x1 · Avaia",
                "Стан, позицію та дії Avaia має підтвердити Core Gateway.",
            ),
            Screen::Inventory => (
                "0x1 · Інвентар",
                "Інвентар недоступний: потрібна авторизована проєкція Core Gateway.\nБот не визначає розміри, вміст або доступні дії.",
            ),
            Screen::Travel => (
                "0x1 · Подорожі",
                "Bond · Щоб оновити поточну позицію в Core, надішли нову Live Location у цьому приватному чаті.\nМаршрути Avaia та xPing ще недоступні.",
            ),
            Screen::MarketPoints => (
                "0x1 · xPing",
                "Не вдалося відкрити реєстр точок 0xda-market.",
            ),
            Screen::Organizations => (
                "0x1 · Організації",
                "Business Bonds і ролі будуть доступні через авторизований Core Gateway.",
            ),
            Screen::Help => (
                "0x1 · Допомога",
                "/start — увійти або головна\n/open — відкрити Mini App\n/login — повторити вхід\n/bond — мій профіль Bond\n/avaia — моя Avaia\n/walk — маршрут Avaia\n/inventory — інвентар і Seeds\n/xping — точки 0xda-market\n/subscription — підписка\nІнша навігація здійснюється кнопками цього повідомлення.",
            ),
            Screen::Unavailable => (
                "0x1 · Недоступно",
                "Потрібні підтверджена AIS-ідентичність, активна Core-сесія і відповідний Gateway. Жодних даних не змінено.",
            ),
            Screen::ConfirmLogin => (
                "0x1 · AIS",
                "Вхід ще не завершено. Заверши його у вікні «Увійти» — результат зʼявиться тут сам. Або надішли /login ще раз.",
            ),
            Screen::LoginFailed => (
                "0x1 · AIS",
                "Вхід не вдався або час на нього минув. Нічого не змінено — спробуй ще раз.",
            ),
            Screen::SignedIn => ("0x1 · Увійшли", signed_in.as_str()),
            Screen::BondModel => (
                "0x1 · Bond · 3D-модель",
                "Не вдалося отримати модель Bond. Спробуй ще раз.",
            ),
            Screen::AvaiaModel => (
                "0x1 · Avaia · 3D-модель",
                "Не вдалося отримати модель Avaia. Спробуй ще раз.",
            ),
        };
        let mut rows = Vec::new();
        if matches!(screen, Screen::Login | Screen::ConfirmLogin) {
            if let Some(url) = login_url {
                rows.push(vec![Button::OpenLoginPage("Увійти", url.clone())]);
            } else {
                rows.push(vec![Button::Navigate("Отримати посилання", Screen::Login)]);
            }
        }
        if screen == Screen::LoginFailed {
            rows.push(vec![Button::Navigate("Спробувати ще", Screen::Login)]);
        }
        if screen == Screen::Travel || screen == Screen::MarketPoints {
            rows.push(vec![Button::Navigate(
                "Точки 0xda-market",
                Screen::MarketPoints,
            )]);
        }
        if screen == Screen::MiniApp {
            rows.push(vec![Button::OpenMiniApp]);
        }
        match screen {
            Screen::Bond => rows.push(vec![Button::Navigate("3D-модель", Screen::BondModel)]),
            Screen::Avaia => rows.push(vec![Button::Navigate("3D-модель", Screen::AvaiaModel)]),
            Screen::BondModel | Screen::AvaiaModel => {
                let body = if screen == Screen::BondModel {
                    AvatarBody::Bond
                } else {
                    AvatarBody::Avaia
                };
                for pair in body.models().chunks(2) {
                    rows.push(
                        pair.iter()
                            .map(|(model, label)| Button::ChooseModel(label, body, model))
                            .collect(),
                    );
                }
            }
            _ => {}
        }
        if screen != Screen::Home {
            rows.push(vec![Button::Navigate("⌂ Головна", Screen::Home)]);
        }
        rows.push(vec![
            Button::Navigate("Bond", Screen::Bond),
            Button::Navigate("Avaia", Screen::Avaia),
        ]);
        rows.push(vec![
            Button::Navigate("Інвентар", Screen::Inventory),
            Button::Navigate("Подорожі", Screen::Travel),
        ]);
        rows.push(vec![
            Button::Navigate("Підписка", Screen::Subscription),
            Button::Navigate("Організації", Screen::Organizations),
        ]);
        rows.push(vec![
            Button::Navigate("AIS", Screen::Login),
            Button::Navigate("Допомога", Screen::Help),
        ]);
        if screen != Screen::MiniApp {
            rows.push(vec![Button::Navigate("Mini App", Screen::MiniApp)]);
        }
        let _ = revision;
        View {
            text: format!("{title}\n\n{description}"),
            rows,
        }
    }
}

#[derive(Debug)]
pub struct UiStore {
    path: PathBuf,
    pub panels: HashMap<i64, Panel>,
}

impl UiStore {
    pub fn open(path: PathBuf) -> io::Result<Self> {
        let panels = match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => HashMap::new(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, panels })
    }

    pub fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        let serialized = serde_json::to_vec(&self.panels).map_err(io::Error::other)?;
        fs::write(&tmp, serialized)?;
        fs::rename(tmp, &self.path)?;
        Ok(())
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_panel_says_nothing_about_the_session() {
        // The panel's login projection lives in memory and is forgotten on a
        // restart, while Core keeps the session; a static line about it would
        // be wrong for a chat that is in fact signed in.
        let view = Panel::new(1, 1).view_for(Screen::Home, None, 1);
        for claim in ["підтверджена", "не підтверджена", "Увійшли", "сесія"]
        {
            assert!(
                !view.text.to_lowercase().contains(&claim.to_lowercase()),
                "{claim}"
            );
        }
        assert!(view.text.contains("/login"));
    }

    #[test]
    fn callback_requires_owner_message_and_current_revision() {
        let mut panel = Panel::new(42, 10);
        assert_eq!(
            panel.callback_target(42, 10, "ui:0:inventory"),
            Some(Screen::Inventory)
        );
        assert_eq!(panel.callback_target(43, 10, "ui:0:inventory"), None);
        assert_eq!(panel.callback_target(42, 11, "ui:0:inventory"), None);
        assert_eq!(panel.callback_target(42, 10, "ui:0:bad"), None);
        assert_eq!(panel.callback_target(42, 10, "ui:0:inventory:extra"), None);
        panel.change_screen(Screen::Inventory, None);
        assert_eq!(panel.callback_target(42, 10, "ui:0:inventory"), None);
        assert_eq!(
            panel.callback_target(42, 10, "ui:1:subscription"),
            Some(Screen::Subscription)
        );
    }

    #[test]
    fn a_model_press_names_only_its_own_bodys_catalogue_on_the_current_panel() {
        let mut panel = Panel::new(42, 10);
        assert_eq!(
            panel.model_choice(42, 10, "ui:0:model:bond:kai-study"),
            Some((AvatarBody::Bond, "kai-study"))
        );
        assert_eq!(
            panel.model_choice(42, 10, "ui:0:model:avaia:avaia-cleaner"),
            Some((AvatarBody::Avaia, "avaia-cleaner"))
        );
        for refused in [
            "ui:0:model:bond:avaia",
            "ui:0:model:avaia:kai-study",
            "ui:0:model:bond:robot",
            "ui:0:model:pet:avaia",
            "ui:0:model:bond:kai-study:extra",
            "ui:0:bond_model",
        ] {
            assert_eq!(panel.model_choice(42, 10, refused), None, "{refused}");
        }
        assert_eq!(
            panel.model_choice(43, 10, "ui:0:model:bond:kai-study"),
            None
        );
        assert_eq!(
            panel.model_choice(42, 11, "ui:0:model:bond:kai-study"),
            None
        );
        assert_eq!(
            panel.callback_target(42, 10, "ui:0:model:bond:kai-study"),
            None
        );
        panel.change_screen(Screen::BondModel, None);
        assert_eq!(
            panel.model_choice(42, 10, "ui:0:model:bond:kai-study"),
            None
        );
    }

    #[test]
    fn bond_and_avaia_lead_to_pickers_of_their_own_models() {
        let panel = Panel::new(42, 10);
        let has = |screen, wanted: &Button| {
            panel
                .view_for(screen, None, 1)
                .rows
                .iter()
                .flatten()
                .any(|button| button == wanted)
        };
        assert!(has(
            Screen::Bond,
            &Button::Navigate("3D-модель", Screen::BondModel)
        ));
        assert!(has(
            Screen::Avaia,
            &Button::Navigate("3D-модель", Screen::AvaiaModel)
        ));
        let choices = |screen| -> Vec<(AvatarBody, &str)> {
            panel
                .view_for(screen, None, 1)
                .rows
                .into_iter()
                .flatten()
                .filter_map(|button| match button {
                    Button::ChooseModel(_, body, model) => Some((body, model)),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(
            choices(Screen::BondModel),
            AvatarBody::Bond
                .models()
                .iter()
                .map(|(model, _)| (AvatarBody::Bond, *model))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            choices(Screen::AvaiaModel),
            vec![
                (AvatarBody::Avaia, "avaia"),
                (AvatarBody::Avaia, "avaia-cleaner")
            ]
        );
        assert!(choices(Screen::Bond).is_empty());
    }

    #[test]
    fn unfinished_commands_are_not_cleanup_candidates_and_replays_are_ignored() {
        let mut panel = Panel::new(42, 10);
        assert_eq!(panel.accept_command(11), Some(None));
        assert_eq!(panel.accept_command(11), None);
        assert_eq!(panel.accept_command(12), Some(None));
        panel.finish_command(11, false);
        panel.finish_command(12, false);
        assert_eq!(panel.accept_command(13), Some(Some(12)));
        panel.finish_command(13, true);
        assert_eq!(panel.accept_command(14), Some(None));
    }

    #[test]
    fn render_is_clearly_unverified_and_does_not_invent_a_subscription() {
        let panel = Panel::new(42, 10);
        let view = panel.view_for(Screen::Subscription, None, 1);
        assert!(view.text.contains("Core"));
        assert!(!view.text.contains("0x0sky"));
        assert!(view.rows.iter().any(|r| {
            r.iter()
                .any(|b| matches!(b, Button::Navigate("Інвентар", Screen::Inventory)))
        }));
    }

    #[test]
    fn cleanup_is_bounded_and_never_claims_full_history() {
        let mut panel = Panel::new(42, 10);
        for id in 1..200 {
            panel.track(id);
        }
        assert_eq!(panel.tracked_messages.len(), MAX_TRACKED_MESSAGES);
        let candidates = panel.cleanup_candidates();
        assert!(candidates.contains(&10));
        assert!(candidates.contains(&199));
        assert!(!candidates.contains(&1));
    }

    #[test]
    fn persist_only_view_metadata_not_oidc_links() {
        let dir = std::env::temp_dir().join(format!("0x1-ui-test-{}", std::process::id()));
        let path = dir.join("ui.json");
        let mut store = UiStore::open(path.clone()).unwrap();
        let mut panel = Panel::new(42, 10);
        panel.change_screen(
            Screen::Login,
            Some(Url::parse("https://auth.aiaiaiai.org/0x1?state=secret").unwrap()),
        );
        store.panels.insert(42, panel);
        store.save().unwrap();
        let content = fs::read_to_string(&path).unwrap();
        assert!(!content.contains("secret"));
        let restored = UiStore::open(path.clone()).unwrap();
        assert_eq!(restored.panels.get(&42).unwrap().screen, Screen::Login);
        assert!(restored.panels.get(&42).unwrap().login_url.is_none());
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
