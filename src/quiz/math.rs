//! The math quiz: an AI-written mental math expression, never asked twice.

use std::{ops::Range, time::Duration};

use anyhow::{Result, anyhow, bail};
use rand::{random_bool, random_range};

use crate::{
    ai::openrouter::{self, ChatRequest, Message, Role},
    bot::Bot,
    db,
};

/// Attempts at a valid, new question before giving up.
const ATTEMPTS: u32 = 5;
/// How long the model may take to write a question.
const TIMEOUT: Duration = Duration::from_secs(30);

const SYSTEM: &str = "You generate simple arithmetic expressions for mental math challenges. Use only whole numbers, \
                      spaces, parentheses and the operators + - * /. Reply with only the expression: no answer, \
                      no equals sign, no markdown, no trailing period. Any division must come out to a whole number.";

const PROMPTS: [&str; 3] = [
    "Generate a simple mental math expression that can be solved in your head. Use basic operations like addition, subtraction, multiplication, or division with small numbers (prefer numbers under 20, maximum 100). Examples: {examples}",
    "Create an easy math problem with 2-4 numbers that someone can calculate mentally. Use addition, subtraction, multiplication, or simple division. Keep numbers small and friendly (single or double digits preferred). Examples: {examples}",
    "Write a simple arithmetic calculation using small, friendly numbers that can be computed without a calculator. Stick to basic operations (+, -, *, /). Examples: {examples}",
];

/// Asks the model for a fresh expression, retrying until one evaluates and hasn't been asked before. Returns the
/// question and its answer.
pub async fn question(bot: &Bot) -> Result<(String, f64)> {
    let ai = bot.ai.as_ref().ok_or_else(|| anyhow!("OpenRouter API key not configured"))?;
    for attempt in 1..=ATTEMPTS {
        let prompt = PROMPTS[random_range(0..PROMPTS.len())].replace("{examples}", &examples());
        let model = &bot.config.openrouter_model;
        let request = ChatRequest {
            model: model.clone(),
            messages: vec![Message::new(Role::System, SYSTEM), Message::new(Role::User, prompt)],
            temperature: openrouter::temperature(model, 0.9),
            reasoning: Some(openrouter::no_reasoning()),
            max_tokens: 50,
            ..ChatRequest::default()
        };
        let question = match ai.complete(&request, TIMEOUT).await {
            Ok(question) => tidy(&question).to_owned(),
            Err(error) => {
                tracing::warn!("Math question generation failed on attempt {attempt}: {error:?}");
                continue;
            }
        };
        let answer = match fasteval::ez_eval(&question, &mut fasteval::EmptyNamespace) {
            Ok(answer) => answer,
            Err(error) => {
                tracing::warn!("Invalid math expression generated '{question}': {error:?}");
                continue;
            }
        };
        if db::quiz::remember(&bot.db, &question, answer).await? {
            return Ok((question, answer));
        }
        tracing::debug!("Question '{question}' already exists, retrying");
    }
    bail!("Failed to generate a valid math question after {ATTEMPTS} attempts")
}

/// The expression without the markdown or full stop models like to wrap it in.
fn tidy(question: &str) -> &str {
    question.trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '`' | '*' | '.'))
}

/// Four random example expressions so each prompt nudges the model somewhere new.
fn examples() -> String {
    let division = |divisors: Range<i32>, results: Range<i32>| {
        let divisor = random_range(divisors);
        format!("{} / {divisor}", divisor * random_range(results))
    };
    let examples = [
        format!("{} + {}", random_range(5..50), random_range(5..50)),
        format!("{} * {}", random_range(3..15), random_range(3..15)),
        if random_bool(0.5) {
            division(2..13, 5..20)
        } else {
            format!("{} - {}", random_range(30..100), random_range(5..30))
        },
        if random_bool(0.3) {
            let [a, b, c] = [(); 3].map(|()| random_range(3..20));
            match random_range(0..3) {
                0 => format!("{a} + {b} + {c}"),
                1 => format!("{} - {b} + {c}", a + b + c),
                _ => format!("{a} + {b} - {c}"),
            }
        } else {
            division(2..11, 5..15)
        },
    ];
    examples.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn examples_are_four_expressions_that_evaluate() {
        let examples = examples();
        let parts: Vec<_> = examples.split(", ").collect();
        assert_eq!(parts.len(), 4);
        for part in parts {
            fasteval::ez_eval(part, &mut fasteval::EmptyNamespace).unwrap();
        }
    }

    #[test]
    fn markdown_and_full_stops_are_trimmed() {
        assert_eq!(tidy("`3 * 4`."), "3 * 4");
        assert_eq!(tidy("**(2 + 3) * 4**\n"), "(2 + 3) * 4");
    }
}
