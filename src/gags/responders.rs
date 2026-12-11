//! Canned answers to messages that consist of exactly one word.

use super::Response;

/// Longest word a responder answers.
const LONGEST: usize = 5;

/// The canned answer to `content`, matched case-insensitively.
pub fn answer(content: &str) -> Option<Response> {
    if content.len() > LONGEST {
        return None;
    }
    Some(match content.to_ascii_uppercase().as_str() {
        "L" => Response::text("+ ratio"),
        "DN" => Response::text("Digital Native"),
        "GN" => Response::text("https://www.youtube.com/watch?v=ykLDTsfnE5A"),
        "CLOWN" => Response::text("You are a clown"),
        "F" => Response::React("🇫"),
        "SKULL" => Response::React("💀"),
        "RUST" => Response::React("🦀"),
        "JAVA" => Response::React("🤮"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_messages_match_case_insensitively() {
        assert_eq!(answer("l"), Some(Response::text("+ ratio")));
        assert_eq!(answer("Skull"), Some(Response::React("💀")));
        assert_eq!(answer("lol"), None);
        assert_eq!(answer("clowns"), None);
    }
}
