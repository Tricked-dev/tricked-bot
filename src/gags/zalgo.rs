//! Text haunted by combining marks.

use rand::RngExt;

/// Stacks one or two random combining marks above and below every character.
pub fn zalgify(text: &str) -> String {
    let mut rng = rand::rng();
    let mut marks = |set: &[char], out: &mut String| {
        for _ in 0..if rng.random_ratio(1, 3) { 2 } else { 1 } {
            out.push(set[rng.random_range(0..set.len())]);
        }
    };
    let mut zalgo = String::with_capacity(text.len() * 6);
    for ch in text.chars() {
        zalgo.push(ch);
        marks(&ZALGO_UP, &mut zalgo);
        marks(&ZALGO_DOWN, &mut zalgo);
    }
    zalgo
}

const ZALGO_UP: [char; 50] = [
    '\u{030e}', /* ̎ */ '\u{0304}', /* ̄ */ '\u{0305}', /* ̅ */
    '\u{033f}', /* ̿ */ '\u{0311}', /* ̑ */ '\u{0306}', /* ̆ */ '\u{0310}', /* ̐ */
    '\u{0352}', /* ͒ */ '\u{0357}', /* ͗ */ '\u{0351}', /* ͑ */ '\u{0307}', /* ̇ */
    '\u{0308}', /* ̈ */ '\u{030a}', /* ̊ */ '\u{0342}', /* ͂ */ '\u{0343}', /* ̓ */
    '\u{0344}', /* ̈́ */ '\u{034a}', /* ͊ */ '\u{034b}', /* ͋ */ '\u{034c}', /* ͌ */
    '\u{0303}', /* ̃ */ '\u{0302}', /* ̂ */ '\u{030c}', /* ̌ */ '\u{0350}', /* ͐ */
    '\u{0300}', /* ̀ */ '\u{0301}', /* ́ */ '\u{030b}', /* ̋ */ '\u{030f}', /* ̏ */
    '\u{0312}', /* ̒ */ '\u{0313}', /* ̓ */ '\u{0314}', /* ̔ */ '\u{033d}', /* ̽ */
    '\u{0309}', /* ̉ */ '\u{0363}', /* ͣ */ '\u{0364}', /* ͤ */ '\u{0365}', /* ͥ */
    '\u{0366}', /* ͦ */ '\u{0367}', /* ͧ */ '\u{0368}', /* ͨ */ '\u{0369}', /* ͩ */
    '\u{036a}', /* ͪ */ '\u{036b}', /* ͫ */ '\u{036c}', /* ͬ */ '\u{036d}', /* ͭ */
    '\u{036e}', /* ͮ */ '\u{036f}', /* ͯ */ '\u{033e}', /* ̾ */ '\u{035b}', /* ͛ */
    '\u{0346}', /* ͆ */ '\u{031a}', /* ̚ */ '\u{030d}', /* ̍ */
];

const ZALGO_DOWN: [char; 40] = [
    '\u{0317}', /* ̗ */ '\u{0318}', /* ̘ */ '\u{0319}', /* ̙ */
    '\u{031c}', /* ̜ */ '\u{031d}', /* ̝ */ '\u{031e}', /* ̞ */ '\u{031f}', /* ̟ */
    '\u{0320}', /* ̠ */ '\u{0324}', /* ̤ */ '\u{0325}', /* ̥ */ '\u{0326}', /* ̦ */
    '\u{0329}', /* ̩ */ '\u{032a}', /* ̪ */ '\u{032b}', /* ̫ */ '\u{032c}', /* ̬ */
    '\u{032d}', /* ̭ */ '\u{032e}', /* ̮ */ '\u{032f}', /* ̯ */ '\u{0330}', /* ̰ */
    '\u{0331}', /* ̱ */ '\u{0332}', /* ̲ */ '\u{0333}', /* ̳ */ '\u{0339}', /* ̹ */
    '\u{033a}', /* ̺ */ '\u{033b}', /* ̻ */ '\u{033c}', /* ̼ */ '\u{0345}', /* ͅ */
    '\u{0347}', /* ͇ */ '\u{0348}', /* ͈ */ '\u{0349}', /* ͉ */ '\u{034d}', /* ͍ */
    '\u{034e}', /* ͎ */ '\u{0353}', /* ͓ */ '\u{0354}', /* ͔ */ '\u{0355}', /* ͕ */
    '\u{0356}', /* ͖ */ '\u{0359}', /* ͙ */ '\u{035a}', /* ͚ */ '\u{0323}', /* ̣ */
    '\u{0316}', /* ̖ */
];

#[cfg(test)]
mod tests {
    #[test]
    fn keeps_the_original_characters_in_order() {
        let zalgo = super::zalgify("hi!");
        let base: String = zalgo.chars().filter(|ch| !('\u{0300}'..='\u{036f}').contains(ch)).collect();
        assert_eq!(base, "hi!");
        assert!(zalgo.chars().count() >= 3 * 3);
    }
}
