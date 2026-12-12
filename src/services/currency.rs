//! Exchange rates for the currency conversion commands.

use std::{collections::HashMap, fmt::Write, sync::Arc, time::Duration};

use anyhow::{Result, bail};
use serde::Deserialize;

use crate::{bot::Bot, sync::write};

/// A currency the conversion commands support, with a fallback rate per US dollar for when the API is down.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Currency {
    pub code: &'static str,
    flag: &'static str,
    symbol: &'static str,
    fallback_rate: f64,
}

pub const USD: Currency = Currency { code: "USD", flag: "💵", symbol: "$", fallback_rate: 1.0 };
pub const EUR: Currency = Currency { code: "EUR", flag: "🇪🇺", symbol: "€", fallback_rate: 0.92 };
pub const JPY: Currency = Currency { code: "JPY", flag: "🇯🇵", symbol: "¥", fallback_rate: 149.0 };
pub const PLN: Currency = Currency { code: "PLN", flag: "🇵🇱", symbol: "", fallback_rate: 4.0 };
pub const CAD: Currency = Currency { code: "CAD", flag: "🇨🇦", symbol: "C$", fallback_rate: 1.36 };

const CURRENCIES: [Currency; 5] = [USD, EUR, JPY, PLN, CAD];

/// Rates per US dollar.
#[derive(Debug, Clone, Default)]
pub struct CurrencyRates(HashMap<String, f64>);

impl CurrencyRates {
    fn per_usd(&self, currency: Currency) -> f64 {
        self.0.get(currency.code).copied().unwrap_or(currency.fallback_rate)
    }

    /// A message converting `amount` of `from` into every other supported currency.
    pub fn convert(&self, amount: f64, from: Currency) -> String {
        let usd = amount / self.per_usd(from);
        let mut message = format!("{} **{}{amount:.2} {}** converts to:\n", from.flag, from.symbol, from.code);
        for to in CURRENCIES.into_iter().filter(|to| *to != from) {
            let converted = usd * self.per_usd(to);
            let _ = write!(message, "\n{} **{}{converted:.2} {}**", to.flag, to.symbol, to.code);
        }
        message
    }
}

#[derive(Deserialize)]
struct ExchangeRateResponse {
    result: String,
    rates: HashMap<String, f64>,
}

/// USD-based rates, no API key required. Tried in order; both return [`ExchangeRateResponse`].
const SOURCES: [&str; 2] =
    ["https://open.er-api.com/v6/latest/USD", "https://allratestoday.com/api/compat/exchangerate-api/v6/latest/USD"];

/// Long enough for a slow reply, short enough that an unreachable source does not hold up the next one.
const TIMEOUT: Duration = Duration::from_secs(15);

/// Fetches rates from the first of `sources` that answers.
async fn fetch(client: &reqwest::Client, sources: &[&str]) -> Result<CurrencyRates> {
    for source in sources {
        match fetch_from(client, source).await {
            Ok(rates) => return Ok(rates),
            Err(error) => tracing::warn!("Failed to fetch currency rates from {source}: {error}"),
        }
    }
    bail!("no exchange rate source answered")
}

async fn fetch_from(client: &reqwest::Client, source: &str) -> Result<CurrencyRates> {
    let data: ExchangeRateResponse =
        client.get(source).timeout(TIMEOUT).send().await?.error_for_status()?.json().await?;
    if data.result != "success" {
        bail!("exchange rate API returned {:?}", data.result);
    }
    Ok(CurrencyRates(data.rates))
}

/// Keeps the bot's rates fresh. The API itself only updates daily.
pub fn spawn_refresh(bot: Arc<Bot>) {
    tokio::spawn(refresh_forever(bot));
}

/// Fetches the rates every six hours.
async fn refresh_forever(bot: Arc<Bot>) -> ! {
    let mut interval = tokio::time::interval(Duration::from_hours(6));
    loop {
        interval.tick().await;
        match fetch(&bot.web, &SOURCES).await {
            Ok(rates) => {
                tracing::info!("Loaded {} currency exchange rates", rates.0.len());
                *write(&bot.currency) = rates;
            }
            Err(error) => tracing::warn!("Failed to fetch currency rates: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_through_usd_into_every_other_currency() {
        let rates = CurrencyRates(HashMap::from([("EUR".into(), 0.5), ("JPY".into(), 100.0)]));
        assert_eq!(
            rates.convert(10.0, EUR),
            "🇪🇺 **€10.00 EUR** converts to:\n\n💵 **$20.00 USD**\n🇯🇵 **¥2000.00 JPY**\n🇵🇱 **80.00 PLN**\n🇨🇦 **C$27.20 CAD**"
        );
    }

    #[tokio::test]
    async fn falls_through_to_the_next_source() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let replies =
                [("503 Service Unavailable", "{}"), ("200 OK", r#"{"result":"success","rates":{"EUR":0.5}}"#)];
            for (status, body) in replies {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0; 1024]).await;
                let length = body.len();
                let reply = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
                socket.write_all(reply.as_bytes()).await.unwrap();
            }
        });

        let (down, up) = (format!("http://{address}/down"), format!("http://{address}/up"));
        let rates = fetch(&reqwest::Client::new(), &[&down, &up]).await.unwrap();
        assert_eq!(rates.per_usd(EUR), 0.5);
        assert!(fetch(&reqwest::Client::new(), &[]).await.is_err());
    }
}
