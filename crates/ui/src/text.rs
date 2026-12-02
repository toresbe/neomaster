//! Display text as the stock UI writes it (2 Dec 2026 run, shots 0386-0396): every word starts
//! with a capital ("Spiegel Im Spiegel", "Für Alina (For Piano)" from lower-case tags), an album
//! tagged "Unknown" reads "Unknown Album", and album and track lists, the queue and now-playing put
//! the track-number tag before the title ("3 - Fratres"; nothing when the tag is empty).

/// Each word's first letter in capitals; the rest is left as tagged ("AC/DC", "McCartney"). A word
/// starts after a space or an opening bracket or quote.
pub fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut start = true;
    for c in s.chars() {
        if start && c.is_alphabetic() {
            out.extend(c.to_uppercase());
            start = false;
        } else {
            out.push(c);
            start = c.is_whitespace() || matches!(c, '(' | '[' | '{' | '"' | '\u{201c}');
        }
    }
    out
}

/// An album title for display: title case, and "Unknown" as "Unknown Album".
pub fn album_title(s: &str) -> String {
    if s.trim().eq_ignore_ascii_case("unknown") {
        return "Unknown Album".to_string();
    }
    title_case(s)
}

/// "N - title" when the track has a number tag, else the title.
pub fn numbered(number: Option<u32>, title: &str) -> String {
    match number {
        Some(n) if n > 0 => format!("{n} - {title}"),
        _ => title.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn as_the_stock_shows_tags() {
        assert_eq!(title_case("spiegel im spiegel"), "Spiegel Im Spiegel");
        assert_eq!(title_case("für alina (for piano)"), "Für Alina (For Piano)");
        assert_eq!(title_case("AC/DC"), "AC/DC");
        assert_eq!(title_case("don't stop"), "Don't Stop");
        assert_eq!(album_title("Unknown"), "Unknown Album");
        assert_eq!(album_title("tabula rasa"), "Tabula Rasa");
        assert_eq!(numbered(Some(3), "Fratres"), "3 - Fratres");
        assert_eq!(numbered(None, "Fratres"), "Fratres");
        assert_eq!(numbered(Some(0), "Fratres"), "Fratres");
    }
}
