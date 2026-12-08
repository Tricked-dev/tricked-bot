//! `/translate`: text through Google Translate's free endpoint.

use anyhow::Result;

use crate::{
    bot::Bot,
    command,
    framework::{Command, CommandError, Ctx, Reply},
};

const ENDPOINT: &str = "https://translate.googleapis.com/translate_a/single";

command! {
    /// Translate text between languages (uses Google Translate API)
    pub struct Translate as "translate" {
        /// Source language code (en, es, fr, de, pl, ja, zh, ru, it, pt, auto)
        from: String,
        /// Target language code (en, es, fr, de, pl, ja, zh, ru, it, pt)
        to: String,
        /// Text to translate
        text: String,
    }
}

impl Command<Bot> for Translate {
    async fn run(self, cx: Ctx<'_, Bot>) -> Result<Reply, CommandError> {
        let translated = translate(&cx.state.web, &self.from, &self.to, &self.text).await?;
        Ok(Reply::new(card(&self, &translated)))
    }
}

/// The translation of `text`, from the nested `[[translated, original, …], …]` segments the endpoint returns.
async fn translate(client: &reqwest::Client, from: &str, to: &str, text: &str) -> Result<String> {
    let json: serde_json::Value = client
        .get(ENDPOINT)
        .query(&[("client", "gtx"), ("sl", from), ("tl", to), ("dt", "t"), ("q", text)])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(json[0].as_array().into_iter().flatten().filter_map(|segment| segment[0].as_str()).collect())
}

fn card(Translate { from, to, text }: &Translate, translated: &str) -> String {
    let translated = if translated.is_empty() { "Translation failed or returned empty result" } else { translated };
    let from = if from == "auto" { "Auto Detected".to_owned() } else { from.to_uppercase() };
    format!(
        "🌐 **Translation** ({from} → {})\n\n**Original:**\n{text}\n\n**Translated:**\n{translated}",
        to.to_uppercase()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_names_both_languages() {
        let command = Translate { from: "auto".into(), to: "pl".into(), text: "hi".into() };
        assert_eq!(
            card(&command, "cześć"),
            "🌐 **Translation** (Auto Detected → PL)\n\n**Original:**\nhi\n\n**Translated:**\ncześć"
        );
        assert!(card(&command, "").ends_with("Translation failed or returned empty result"));
    }
}
