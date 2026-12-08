//! "im tired" → "Hi tired i'm Tricked-bot", for short messages.

use super::Response;

/// Messages with this many words or more are left alone.
const MAX_WORDS: usize = 4;

/// The joke for `content`, whose lower-case form is `lower`.
pub fn answer(lower: &str, content: &str) -> Option<Response> {
    let separator = ["im", "i am"].into_iter().find(|separator| lower.contains(separator))?;
    if lower.split(' ').count() >= MAX_WORDS || lower.contains("https://") {
        return None;
    }
    // Split the original text so the name keeps its casing; mixed-case separators fall back to the whole message.
    let name = content.rsplit(separator).next()?.trim();
    (!name.is_empty()).then(|| Response::text(format!("Hi {name} i'm Tricked-bot")).reply())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_short_introductions_are_answered() {
        let joke = |text: &str| answer(&text.to_lowercase(), text);
        assert_eq!(joke("im Hungry"), Some(Response::text("Hi Hungry i'm Tricked-bot").reply()));
        assert_eq!(joke("i am tired"), Some(Response::text("Hi tired i'm Tricked-bot").reply()));
        assert_eq!(joke("im"), None);
        assert_eq!(joke("im going to the shop"), None);
        assert_eq!(joke("im https://example.com"), None);
        assert_eq!(joke("hello there"), None);
    }
}
