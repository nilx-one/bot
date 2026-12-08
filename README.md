# 0x1 Bot — Telegram text client

**Status:** Telegram transport with a single-message UI and optional AIS login-start; no verified Core product session, game writes, or production cutover yet.

This repository is the **fourth 0x1 client**, and its first text-only client. Players use 0x1 directly in the `@nilxone_bot` chat. The optional Mini App opens the Web interface inside the same bot. The same Rust Core owns Bond, Avaia, inventory, interactions, sessions, progression, and spatial semantics across text and graphical clients.

The existing Telegram Mini App stays in [nilx-one/web](https://github.com/nilx-one/web) as an independent **Web presentation**. The bot is an independently deployable text runtime, but chat and embedded Mini App target **one logical Telegram product client** only after Core verifies the same Bond, Telegram host, physical device and session-bound single-use proof. The continuity contract is defined in [0x1 #90](https://github.com/nilx-one/0x1/pull/90); its implementation is tracked in [bot #2](https://github.com/nilx-one/bot/issues/2).

## Ownership

- aiaiaiai Identity Service (AIS) owns passwords, provider bindings and verified identity.
- nilx-one/core owns product session activation, game state, permissions, and deterministic commands, errors and text projections.
- nilx-one/bot verifies Telegram transport context, sends typed requests to a least-privilege Core Gateway when available, and renders responses as text.
- prism-hub routes between services where installed; it never owns Bond or game state.

## What this PR implements

The Telegram transport uses Rust and Teloxide. Private, original human commands:

- /start: start the Core-hosted AIS sign-in flow; a chat that is already signed in sees its session instead (offline Home if no gateway is configured).
- /open: optional shortcut that shows the button to open the embedded Mini App. The WebView uses its own sign-in, and Core handles any transfer of the active game.
- /help: explain basic commands and honest availability.
- /login: compatibility command to restart the same AIS sign-in flow; fail closed when unavailable.
- Other slash commands: reply in text that a verified AIS identity and Core Gateway are required. No gameplay mutation.

Forwarded messages, bot senders and groups are not eligible command sources. The Mini App opens only when the user taps its launch button. A command cannot create location truth or a BondChain.

## Single-message Telegram UI

- `/start`, `/login`, `/subscription`, `/help` and `/open` are top-level commands. `/open` is **not** a synonym for `/start`: it is the explicit entry to the Mini App launch panel. Features such as Bond, Avaia, inventory, subscriptions, organizations and eligible travel are navigated via Inline Keyboard, **not** additional slash commands.
- The private text client follows Prism Bot's [Slot UI v1](https://github.com/aiaiaiai-org/prism-bot/blob/master/docs/slot-ui.md). Typed commands and buttons edit one main panel without replacing it. A definitely missing panel is recreated only through a deliberate `/start`; a timeout or a generic edit failure does not create a second one. Callbacks check sender, originating message and revision.
- After an accepted visible reply or panel refresh, command cleanup removes only the incoming command, best effort. An unanswered finished command can be replaced visually by the next accepted command in the same chat. This is presentation cleanup, never a cancellation, retry or reversal of the underlying action.
- `BOT_UI_STATE_PATH` stores presentation metadata only, including the main slot, optional location feedback slot, and most recent command IDs. It never persists AIS URLs, credentials, game state or session authority.
- `/subscription` is a navigation shortcut. Without a real verified Core session, its screen reports unavailability; it does not fabricate Special/Exclusive status. No arbitrary text prompts navigate the world.
- **Sign-in completion:** `/start` or `/login` asks the Core login host to start a transaction. «Увійти» then opens the AIS sign-in page `auth.aiaiaiai.org/0x1` as a Telegram **Mini App button**. It is the AIS page, not the game Mini App. Inside Telegram the page passes Telegram's signed `initData` through AIS to the login host, which verifies it with the bot token against the sender of the initiating command. After sign-in the page plays its stages and closes, and the player is back in the chat. After either command the bot asks `POST /api/v1/telegram/login/confirm` every 2.5 seconds, for at most 10 minutes, with the sender, chat and original command message. As soon as the browser step is verified, Core opens this chat's product session in the shared product database and the panel shows «Увійшли». A failed browser step (`login_failed`) or the end of the wait shows «Вхід не вдався» with «Спробувати ще». Nothing is pressed in the chat. The bot holds no token and keeps only `{profile_id, pub_dress, active}` for display.
- On a future verified Core login-completion event, the bot must delete *observed and deletable* prior messages best-effort (Telegram limits history deletion, including a 48-hour window), edit the existing home panel (or create it only if no live slot is bound). Never claim a whole chat was cleared. The Core callback and this post-auth transition are separate dependent work, not operational in this test UI.
- A restarted bot reuses stored presentation metadata. No restored panel proves that a session is active.

## Sign-in attempts (Single Active Client)

While the chat is the Bond's active client, another device that signs in asks it first (nilx-one/core `docs/client-activation.md`). The bot pulls Core's notification queue (`/api/v1/telegram/notifications/pull`, signed like login start) every five seconds and words two kinds the way every other 0x1 client does:

- `activation_requested`: «Було помічено спробу увійти з {пристрій — місце}.» with **Дозволити** / **Відхилити** (forwarded to `/api/v1/telegram/activation/answer`) and **Це не ви? Змінити пароль**;
- `sign_in_attempt_missed` (nobody answered within 15 minutes): the same text with «Ви не відповіли протягом 15 хвилин.», **Це я** (removes the message) and **Це не ви? Змінити пароль**.

«Це не ви?» opens `https://auth.aiaiaiai.org/password?client_id=0x1`. Changing the password there makes Core end every session of the Bond, this chat included. Only the chat's own sender can press; delivery is at least once and acknowledged after sending. Other notification kinds stay queued for their own adapter.

## Special for seeds — verified Telegram Market channel (staged)

The initial Market integration is **not a purchase button**. It establishes
verified Telegram-to-Market customer identity and looks up whether that Market
customer's provider account is linked to an existing 0x1 Bond. It uses Market's
documented `POST /v1/auth/external` and `GET /v1/issuer-accounts/0x1`
contracts, with a short-lived signed `X-Market-Customer-Assertion` backed by
HMAC-SHA256. **The POST is an identity write:** Market may create its own
local customer account when that provider first authenticates. It does not
create a Bond, debit seeds or issue a subscription. This staged adapter is
currently unwired, so merely deploying PR #6 will not register users.

All settings are optional **only together**, for a trusted staging adapter:

~~~sh
# The Telegram bot can run independently of this staged adapter.
# MARKET_CHANNEL_ORIGIN=https://0xda-market.nilx.one/
# MARKET_CHANNEL_PUBLIC_TOKEN=<market-channel-api-token>
# MARKET_CHANNEL_ASSERTION_SECRET=<market-channel-signing-secret-at-least-32-bytes>
~~~

Market's issuer directory owns its own public-handle grammar: an account may
be linked as `zero` or `0x0sky`; the bot does not impose a `0x` prefix.
A missing, invalid or unavailable directory response is not an absent
subscription or permission to buy.

The channel secret is shared **only** with the authenticated Market verifier.
Do not use the issuer token or `NILX_BROWSER_HANDOFF_TOKEN` as the channel
secret. A Telegram username or arbitrary provider ID cannot supply a customer
assertion. The adapter remains unconnected to the live bot panel until the
trusted Core product-session gate and provider-link continuity are reviewed.

**No orders are submitted here.** Completing purchase requires a Core-authorized
active client, Market's verified channel-user check, current active Special
seeds prices, explicit confirmation, idempotent `POST /v1/issuer-orders`,
order status, cancellation/recovery and issuer worker fulfillment. Market's
`ENABLE_ISSUER_ORDER_ROUTES`, Core's `MARKET_ISSUER_WORKER`, catalog SKU
activation, production secrets and deploy remain disabled until independent
E2E evidence and explicit authorization. Read the
[Market issuer-order contract](https://github.com/0xda-market/core/blob/master/docs/architecture/issuer-orders.md)
and [Core's subscription contract](https://github.com/nilx-one/core/blob/master/docs/subscriptions.md).

## Walking to a paid Special without a map (staged)

A text client has no MapLibre, yet Core's [Special pickup](https://github.com/nilx-one/core/blob/master/docs/special-pickup.md)
contract needs `walk_route_available`: whether the Avaia can walk to the
pickup point. The bot answers it from the same self-hosted map archive the
Web client draws, with Core doing every rule:

~~~text
BOT_MAP_ARCHIVE_URL ── HTTP Range ──▶ src/pmtiles.rs (header, directories, gzip off)
  ──▶ z14 tiles around both ends ──▶ Core vector_tile::build_walk_graph_from_tiles
  ──▶ Core snap + reach ──▶ walk_route_available ──▶ Core special_pickup_choices
~~~

- `src/pmtiles.rs` is a bounded PMTiles v3 reader: MVT only, gzip or no
  compression, at most 4 MiB per range and 16 MiB inflated, redirects refused,
  `https` only (plain `http` only for `localhost`). Tile ids match the
  `pmtiles` npm reader.
- `src/walk.rs` reads the archive only for a **paid** item whose Avaia stands
  **inside** Core's 300 m radius, at most 16 tiles. A route counts when the
  roads join any place within Core's 30 m snap distance of one end to any
  within it of the other (up to 8 candidates each), so a disconnected stub
  next to the Avaia does not hide the street behind it.
- Any failure to read the archive **fails closed**: no walk suggestion; xPing
  stays offered exactly as Core decides.
- **Unwired.** `paid`, the Avaia's in-world position and the BusinessPoint
  must come from a verified Core Gateway response, which does not exist yet.
  Nothing here dispatches xPing, starts a walk, moves an Avaia or proves
  payment or presence.

~~~sh
# Optional, staged: the public map archive the Web client draws.
# BOT_MAP_ARCHIVE_URL=https://nilx.one/map/0.1.0/basemap.pmtiles
~~~

## Text-client feature scope

Every 0x1 product capability available in Web or native clients must also be usable directly in Telegram chat under the same Core permissions. This includes Bond/Avaia, inventory and items, subscriptions, organizations and eligible travel. Chat flows must work independently of the Mini App. It uses typed Core read/actions and parity tests, not a second set of rules or language-model inference. Work is tracked in [Core #123](https://github.com/nilx-one/core/issues/123) and [Core #124](https://github.com/nilx-one/core/issues/124).

AIS sign-in is a separate dependency ([bot #3](https://github.com/nilx-one/bot/issues/3)). Core must verify the same Bond + Telegram host + physical device before chat and Mini App join the **same logical product session**; distinct surfaces keep different scoped credentials, and external browsers/other devices still obey Single Active Client. This Core continuity mechanism is pending [Core #122](https://github.com/nilx-one/core/issues/122).

## Telegram login and Mini App boundary

The planned production target is one `@nilxone_bot` on `edge-dev-1`. Bot
handles `/start` and `/login` and claims the verified login for the initiating command. The
dedicated Core login host creates the login transaction, receives the AIS
callback at `https://nilx.one/api/v1/telegram/login/callback`, and verifies
the AIS Telegram binding against the initiating sender. Core uses the shared
0x1 product database and creates the product session when the bot claims
the verified callback for the original command message.

Telegram loads `nilx-one/web@telegram` when the user opens the optional Mini
App. The chat login uses Bot, Core and AIS.

The existing Web Identity adapter is transitional. Route the Telegram login
paths to the Core host and give Telegram updates to a single consumer at
cutover. The host work is tracked in [Core #164](https://github.com/nilx-one/core/pull/164).

### Staged AIS login-start adapter

Both /start and /login ask the dedicated Core Telegram login host for a
short-lived, single-use OIDC transaction, and only then sends the user to the
AIS page. The bot never guesses an authorization URL, checks a password,
receives a callback token, links a Bond or activates a product session.

The Gateway must implement a service-authenticated
POST /api/v1/telegram/login/start request and return a URL for
https://auth.aiaiaiai.org/0x1 containing state, nonce, code+PKCE S256 and the
dedicated registered Telegram callback. It must bind the real Telegram sender,
persist/consume the transaction, check signed AIS subject continuity and require
explicit account-link confirmation before any Bond binding.

The bot needs no credential of its own. It signs each request to the login
host with HMAC-SHA256 under a key derived from `TELEGRAM_BOT_TOKEN`, the token
it already runs with (`nilxone_api::bot_login::sign_request`, header
`x-0x1-telegram-bot-signature`). The host holds the same token and accepts a
signature for 60 seconds. Whoever holds the token already controls the chat,
so the signature grants no new authority. AIS proves the Telegram link inside
the ID token (`telegram_binding`), so the host holds no AIS key either.

Optional login settings (both or neither):

~~~sh
export BOT_LOGIN_START_URL=https://nilx.one/api/v1/telegram/login/start
export BOT_OIDC_CALLBACK_URL=https://nilx.one/api/v1/telegram/login/callback
~~~

`BOT_LOGIN_START_URL` must be the HTTPS login endpoint on the default port.
Confirmation goes to the same host. A host name proves nothing about the
network it resolves on, so plain HTTP is never accepted, not even for an
"internal" name. The retired `BOT_AIS_SIGNING_SEED`, `BOT_AIS_KEY_ID` and
`BOT_GATEWAY_SERVICE_TOKEN` stop the bot at startup if they are still set.

Trust boundary. The shared Bot API token authenticates only the **workload**:
the request comes from the `@nilxone_bot` runtime. It never establishes who the
user is or what they consent to. The user's identity comes from AIS: the
browser sign-in and its Telegram binding. Their consent is the sign-in they
complete themselves, and the callback proves it is the `/login` sender's own
account (AIS binding or their own Telegram `initData`). The
token is sensitive in both processes, the bot and the login host. Rotating it
in @BotFather invalidates both at once, so a rotation must update the bot, the
login host and Identity together.

## Production runtime

Run the bot only on `edge-dev-1`. Provide `TELEGRAM_BOT_TOKEN` for
`@nilxone_bot` through the deployment secret store. Use a writable persistent
path for `BOT_UI_STATE_PATH`.

Run `nilx-one-bot --check` with the deployment environment before the cutover.
It validates configuration and checks the token's bot identity via Telegram
`getMe`. The check exits before polling. Start `nilx-one-bot` after verifying
that no other process polls for this bot.

## Verification

Full CI runs Rust format, Clippy and tests, and keeps the static bot binary as an artifact.

## Automatic deploy

Every green Full CI on `master` attests the static bot binary it verified (artifact attestation, `actions/attest-build-provenance`). aiaiaiai-org/infra delivers it on its own (**Deliver Telegram runtime**, every 10 minutes and on dispatch):
- it takes this repository's `master` head and Core's `master` head;
- it verifies each binary's attestation against the producing workflow, branch and commit;
- it replaces the running login host and bot on `edge-dev-1` with Infra's `deploy/telegram-runtime/upgrade.sh`.

This repository holds no SSH key, token or webhook secret for Infra.

### Manual administrator directory delivery

The on-host operator may invoke the Bot binary with
`--operator-export-preview` or `--operator-export-send`, with a transient
versioned report on local stdin. This is not a Telegram command or a network
gateway. The authorized edge workflow resolves recipients from current 0x1
roles and verified sessions. The Bot has no database access; it verifies the
actual bot and each private chat before delivery, sends a protected text
file, and returns only aggregate counts. The Bot does not persist or log
the addresses or chat IDs and does not automatically retry uncertain sends.
