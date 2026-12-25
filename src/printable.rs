//! Text from a file, made safe to print. An error can quote a name from a
//! session or proof that someone else made, and a terminal obeys control
//! characters: they can set its title, move the cursor, or fill the clipboard.

/// `text` with every control character but a line break and a tab written out,
/// and every mark that reverses the reading direction too.
pub fn printable(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars() {
        let hidden = matches!(letter, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if hidden || (letter.is_control() && !matches!(letter, '\n' | '\t')) {
            out.extend(letter.escape_unicode());
        } else {
            out.push(letter);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_characters_are_written_out_and_names_stay() {
        assert_eq!(printable("Pokémon ♀ é\n\tok"), "Pokémon ♀ é\n\tok");
        assert_eq!(printable("a\x1b]0;title\x07b"), "a\\u{1b}]0;title\\u{7}b");
        assert_eq!(printable("\u{9b}2J\r\x7f"), "\\u{9b}2J\\u{d}\\u{7f}");
        assert_eq!(printable("\u{202e}vas"), "\\u{202e}vas");
    }
}
