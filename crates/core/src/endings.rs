//! A definition file's line endings and byte-order mark (#24). Hangar's text
//! edits work on `\n` lines with no byte-order mark, so an edit gets the file
//! that way and its result goes back the way the file was: a Windows-saved
//! file is not rewritten whole by a one-line change, and a BOM stays first.
//! A file that mixes endings, or holds a carriage return that ends no line,
//! is refused: no single form would keep it as written.

const BOM: char = '\u{feff}';

/// How a file ends its lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// `\n` (or no line break at all).
    Lf,
    /// `\r\n` on every line.
    Crlf,
}

/// What an edit must put back: the endings, and whether a BOM led the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub ending: Ending,
    pub bom: bool,
}

/// The file's endings, or why it cannot be edited as text.
pub fn of(text: &str) -> Result<Ending, String> {
    let crlf = text.matches("\r\n").count();
    if text.matches('\r').count() != crlf {
        return Err("has a carriage return that ends no line; save it with Unix or Windows line endings, then try again".into());
    }
    match crlf {
        0 => Ok(Ending::Lf),
        n if n == text.matches('\n').count() => Ok(Ending::Crlf),
        _ => Err("mixes Windows and Unix line endings; save it with one kind, then try again".into()),
    }
}

/// `text` with `\n` endings and no BOM, and its shape to restore, or why not.
pub fn split(text: &str) -> Result<(String, Shape), String> {
    let (body, bom) = match text.strip_prefix(BOM) {
        Some(rest) => (rest, true),
        None => (text, false),
    };
    let ending = of(body)?;
    let lf = if ending == Ending::Crlf { body.replace("\r\n", "\n") } else { body.to_string() };
    Ok((lf, Shape { ending, bom }))
}

/// `text` (`\n` endings, no BOM) written in `shape`. Refused when the edit
/// added a carriage return or a BOM: its text came from outside, and either
/// would change the file in a way the preview does not show.
pub fn restore(text: &str, shape: Shape) -> Result<String, String> {
    if text.contains('\r') || text.contains(BOM) {
        return Err("the change holds a carriage return or byte-order mark, which Hangar does not write".into());
    }
    let body = if shape.ending == Ending::Crlf { text.replace('\n', "\r\n") } else { text.to_string() };
    Ok(if shape.bom { format!("{BOM}{body}") } else { body })
}

/// `text` with `\n` endings and no BOM, for reading and hashing (a file that
/// cannot be split is returned with only its `\r\n` made `\n`).
pub fn normalized(text: &str) -> String {
    split(text).map(|(t, _)| t).unwrap_or_else(|_| text.strip_prefix(BOM).unwrap_or(text).replace("\r\n", "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LF: Shape = Shape { ending: Ending::Lf, bom: false };

    #[test]
    fn endings_are_told_apart() {
        assert_eq!(of(""), Ok(Ending::Lf));
        assert_eq!(of("one line, no break"), Ok(Ending::Lf));
        assert_eq!(of("a\nb\n"), Ok(Ending::Lf));
        assert_eq!(of("a\r\nb\r\n"), Ok(Ending::Crlf));
        assert_eq!(of("a\r\nb"), Ok(Ending::Crlf), "no final newline");
        assert!(of("a\r\nb\n").is_err(), "mixed");
        for lone in ["a\r\r\nb\r\n", "a\rb\n", "a\r\nb\r", "x\r"] {
            assert!(of(lone).is_err(), "{lone:?}: a carriage return that ends no line");
        }
    }

    #[test]
    fn a_file_comes_back_byte_for_byte() {
        for t in ["a\r\nb\r\n", "a\r\nb", "\u{feff}name: x\r\n", "\u{feff}name: x\n", "a\nb\n", ""] {
            let (lf, shape) = split(t).expect("splits");
            assert!(!lf.contains('\r') && !lf.contains(BOM), "{lf:?}");
            assert_eq!(restore(&lf, shape).expect("restores"), t);
        }
        // An edit that adds a line gets the file's ending, and the BOM stays first.
        let (lf, shape) = split("\u{feff}a\r\nb\r\n").expect("splits");
        assert_eq!(restore(&format!("x\n{lf}c\n"), shape).expect("restores"), "\u{feff}x\r\na\r\nb\r\nc\r\n");
    }

    #[test]
    fn an_edit_may_not_add_a_carriage_return_or_a_bom() {
        assert!(restore("a: \"x\ry\"\n", LF).is_err());
        assert!(restore("a\u{feff}\n", LF).is_err());
    }

    #[test]
    fn normalized_text_ignores_how_lines_end() {
        assert_eq!(normalized("\u{feff}a\r\nb\r\n"), normalized("a\nb\n"));
        assert_eq!(normalized("a\r\nb\n"), "a\nb\n", "mixed: still comparable");
    }
}
