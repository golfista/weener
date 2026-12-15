//! The active Epic account's balance for Steam's own balance spot (the account pill and "View My
//! Wallet"): the Epic wallet and Epic Rewards merged into one amount (user, 2026-12-08).
//!
//! One read-only call to Epic's store platform service with the account's legendary login,
//! identifying as the Epic Games Launcher like links.rs does (Cloudflare challenges other clients).
//! Epic formats both amounts in the account's currency; the total is written the same way.
//! Tokens never reach the log.

use crate::state::State;
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const URL: &str = "https://egs-platform-service.store.epicgames.com/api/v1/private/egs/account/wallet";
const LAUNCHER_UA: &str = "EpicGamesLauncher/17.0.0-37218497+++Portal+Release-Live Windows/10.0.26100.1.256.64bit";

struct Cached {
    account: String,
    value: Value,
    at: Instant,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);
static RUNNING: Mutex<bool> = Mutex::new(false);

/// The last balance read for the active account (null before the first answer).
pub fn get(state: &State) -> Value {
    let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
    let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match (c.as_ref(), active) {
        (Some(c), Some(a)) if c.account == a => c.value.clone(),
        _ => Value::Null,
    }
}

/// Reads the balance again unless it was read less than `max_age` ago; emits `wallet.changed`
/// when it differs. Runs on its own thread; a second call while one runs is dropped.
pub fn refresh_async(state: std::sync::Arc<State>, max_age: Duration) {
    {
        let active = state.accounts.lock().unwrap_or_else(|e| e.into_inner()).active().map(|a| a.id.clone());
        let c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(c), Some(a)) = (c.as_ref(), active) {
            if c.account == a && c.at.elapsed() < max_age {
                return;
            }
        }
        let mut r = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if *r {
            return;
        }
        *r = true;
    }
    std::thread::spawn(move || {
        let res = read(&state);
        *RUNNING.lock().unwrap_or_else(|e| e.into_inner()) = false;
        match res {
            Ok((account, value)) => {
                let changed = {
                    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
                    let changed = c.as_ref().map(|c| c.account != account || c.value != value).unwrap_or(true);
                    *c = Some(Cached { account, value: value.clone(), at: Instant::now() });
                    changed
                };
                if changed {
                    state.emit("wallet.changed", value);
                }
            }
            Err(e) => crate::log(&format!("epic balance: {e}")),
        }
    });
}

fn read(state: &State) -> Result<(String, Value), String> {
    let (me, token) = crate::social::active_token(state)?;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(20))).http_status_as_error(false).build().into();
    let mut res = agent
        .get(&format!("{URL}?locale=en-US&store=EGS"))
        .header("User-Agent", LAUNCHER_UA)
        .header("Authorization", &format!("bearer {token}"))
        .call()
        .map_err(|e| e.to_string())?;
    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let v: Value = serde_json::from_str(&res.body_mut().read_to_string().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let wallet = v["wallet"]["balance"].as_str().unwrap_or("").to_string();
    let rewards = v["epicRewards"]["balance"].as_str().unwrap_or("").to_string();
    let minor = digits(&wallet) + digits(&rewards);
    let template = if !rewards.is_empty() { &rewards } else { &wallet };
    let total = if template.is_empty() { String::new() } else { format_like(template, minor) };
    Ok((me, json!({ "wallet": wallet, "rewards": rewards, "total": total, "totalMinor": minor })))
}

/// An amount Epic wrote with its currency's fixed decimals ("$1,234.56", "¥1,234") in minor units.
fn digits(s: &str) -> u64 {
    s.chars().filter(|c| c.is_ascii_digit()).fold(0u64, |n, c| n.saturating_mul(10).saturating_add(c as u64 - '0' as u64))
}

/// `minor` written the way `template` is written: same currency text, decimal mark and grouping.
fn format_like(template: &str, minor: u64) -> String {
    let chars: Vec<char> = template.chars().collect();
    let (Some(first), Some(last)) = (chars.iter().position(|c| c.is_ascii_digit()), chars.iter().rposition(|c| c.is_ascii_digit())) else {
        return template.to_string();
    };
    let number: Vec<char> = chars[first..=last].to_vec();
    // The decimal mark: the last separator, when exactly two digits follow it.
    let last_sep = number.iter().rposition(|c| !c.is_ascii_digit());
    let (decimals, dec_mark) = match last_sep {
        Some(i) if number.len() - i - 1 == 2 => (2u32, Some(number[i])),
        _ => (0, None),
    };
    let group = number
        .iter()
        .enumerate()
        .find(|(i, c)| !c.is_ascii_digit() && Some(*i) != last_sep.filter(|_| dec_mark.is_some()))
        .map(|(_, c)| *c)
        .unwrap_or(if dec_mark == Some(',') { '.' } else { ',' });
    let scale = 10u64.pow(decimals);
    let whole = (minor / scale).to_string();
    let mut grouped = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            grouped.push(group);
        }
        grouped.push(c);
    }
    if let Some(m) = dec_mark {
        grouped.push(m);
        grouped.push_str(&format!("{:0width$}", minor % scale, width = decimals as usize));
    }
    let prefix: String = chars[..first].iter().collect();
    let suffix: String = chars[last + 1..].iter().collect();
    format!("{prefix}{grouped}{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_in_the_same_format() {
        assert_eq!(digits("$0.00") + digits("$5.55"), 555);
        assert_eq!(format_like("$5.55", 555), "$5.55");
        assert_eq!(format_like("$0.00", 123456), "$1,234.56");
        assert_eq!(format_like("9,63 €", 100963), "1.009,63 €");
        assert_eq!(format_like("€9.63", 1000), "€10.00");
        assert_eq!(format_like("¥1,234", 2468), "¥2,468");
        assert_eq!(format_like("R$ 5,00", 1500), "R$ 15,00");
    }
}
