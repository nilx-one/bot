// © 2026 aiaiaiai · aiaiaiai.org
// SPDX-License-Identifier: MPL-2.0

//! Local operator handoff: no HTTP listener, database connection or Telegram command.

use std::{
    collections::BTreeSet,
    io::{self, Read},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use teloxide::{prelude::*, types::InputFile};

const MAX_STDIN_BYTES: u64 = 4 * 1024 * 1024;
const MAX_CHATS: usize = 100;
const MAX_HANDOFF_AGE_SECS: u64 = 120;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Handoff {
    version: u8,
    bot_id: u64,
    created_at: u64,
    addresses: Vec<String>,
    chat_ids: BTreeSet<i64>,
}

#[derive(Serialize)]
struct Receipt {
    row_count: usize,
    eligible: usize,
    ready: usize,
    sent: usize,
    skipped: usize,
    unconfirmed: usize,
}

fn epoch() -> io::Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| io::Error::other("Operator clock unavailable"))
}

impl Handoff {
    fn read(input: impl Read, now: u64) -> io::Result<Self> {
        let mut payload = Vec::new();
        input.take(MAX_STDIN_BYTES + 1).read_to_end(&mut payload)?;
        if payload.len() as u64 > MAX_STDIN_BYTES {
            return Err(io::Error::other("Operator handoff is too large"));
        }
        let handoff: Self = serde_json::from_slice(&payload)
            .map_err(|_| io::Error::other("Invalid operator handoff"))?;
        if handoff.version != 1
            || handoff.bot_id == 0
            || !handoff.is_fresh(now)
            || handoff.chat_ids.len() > MAX_CHATS
            || handoff.chat_ids.iter().any(|&id| id <= 0)
            || handoff.addresses.iter().any(|addr| {
                !addr.starts_with("0x")
                    || addr.len() > 256
                    || addr.chars().any(|c| c.is_control() || c.is_whitespace())
            })
        {
            return Err(io::Error::other("Operator handoff failed validation"));
        }
        Ok(handoff)
    }

    fn is_fresh(&self, now: u64) -> bool {
        self.created_at <= now.saturating_add(5)
            && now.saturating_sub(self.created_at) <= MAX_HANDOFF_AGE_SECS
    }
}

/// One address per line; empty when there is none.
fn document_of(addresses: &[String]) -> Vec<u8> {
    if addresses.is_empty() {
        Vec::new()
    } else {
        (addresses.join("\n") + "\n").into_bytes()
    }
}

pub async fn run(bot: &Bot, verified_bot_id: u64, send: bool) -> io::Result<()> {
    let handoff = Handoff::read(io::stdin().lock(), epoch()?)?;
    if handoff.bot_id != verified_bot_id {
        return Err(io::Error::other("Operator handoff targets another bot"));
    }
    let mut receipt = Receipt {
        row_count: handoff.addresses.len(),
        eligible: handoff.chat_ids.len(),
        ready: 0,
        sent: 0,
        skipped: 0,
        unconfirmed: 0,
    };
    let document = document_of(&handoff.addresses);
    for id in handoff.chat_ids.iter().copied().map(ChatId) {
        let private = bot
            .get_chat(id)
            .await
            .is_ok_and(|chat| chat.id == id && chat.is_private());
        if !private || !handoff.is_fresh(epoch()?) {
            receipt.skipped += 1;
            continue;
        }
        receipt.ready += 1;
        // Telegram refuses an empty document: with no address there is
        // nothing to deliver, so nothing is sent and nothing is uncertain.
        if send && document.is_empty() {
            receipt.skipped += 1;
            continue;
        }
        if send {
            let file = InputFile::memory(document.clone()).file_name("0x1-pub-dress.txt");
            let delivered = bot
                .send_document(id, file)
                .caption(format!("0x1 · Registered Bonds: {}", receipt.row_count))
                .protect_content(true)
                .await
                .is_ok_and(|message| message.chat.id == id && message.chat.is_private());
            if delivered {
                receipt.sent += 1;
            } else {
                // No resend on ambiguous Telegram results.
                receipt.unconfirmed += 1;
            }
        }
    }
    println!(
        "{}",
        serde_json::to_string(&receipt).map_err(io::Error::other)?
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_fresh_address_projection_and_deduplicates_chats() {
        let payload = r#"{"version":1,"bot_id":123,"created_at":10,"addresses":["0x1небо"],"chat_ids":[42,42]}"#;
        let handoff = Handoff::read(payload.as_bytes(), 10).unwrap();
        assert_eq!(handoff.chat_ids, BTreeSet::from([42]));
        assert_eq!(handoff.addresses, ["0x1небо"]);
        assert!(Handoff::read(payload.as_bytes(), 131).is_err());
        assert!(Handoff::read(payload.as_bytes(), 4).is_err());
    }

    #[test]
    fn an_empty_projection_is_an_empty_document_and_a_list_is_one_per_line() {
        assert!(document_of(&[]).is_empty());
        assert_eq!(
            document_of(&["0x1a".to_owned(), "0x1b".to_owned()]),
            b"0x1a\n0x1b\n"
        );
    }

    #[test]
    fn rejects_group_ids_and_non_address_data_without_logging_input() {
        for (addr, id) in [("0x1test", -42), (r"0x1test\nother", 42), ("token", 42)] {
            let payload = format!(
                r#"{{"version":1,"bot_id":123,"created_at":10,"addresses":["{addr}"],"chat_ids":[{id}]}}"#
            );
            assert!(matches!(
                Handoff::read(payload.as_bytes(), 10),
                Err(e) if e.to_string() == "Operator handoff failed validation"
            ));
        }
    }
}
