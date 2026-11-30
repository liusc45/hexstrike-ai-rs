#[derive(Debug, PartialEq)]
pub enum TokenizeError {
    UnbalancedQuote,
    TrailingBackslash,
}

#[derive(Debug, PartialEq)]
pub enum Tokenized {
    Args(Vec<String>),
    NeedsShell(String),
}

pub fn tokenize(input: &str) -> Result<Tokenized, TokenizeError> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(x) => current.push(x),
                        None => return Err(TokenizeError::UnbalancedQuote),
                    }
                }
            }
            '"' => {
                started = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(y @ ('"' | '\\' | '$' | '`')) => current.push(y),
                            Some('\n') => {}
                            Some(y) => {
                                current.push('\\');
                                current.push(y);
                            }
                            None => return Err(TokenizeError::TrailingBackslash),
                        },
                        Some(found @ ('$' | '`')) => {
                            return Ok(Tokenized::NeedsShell(found.to_string()));
                        }
                        Some(x) => current.push(x),
                        None => return Err(TokenizeError::UnbalancedQuote),
                    }
                }
            }
            '\\' => match chars.next() {
                Some('\n') => {}
                Some(y) => {
                    started = true;
                    current.push(y);
                }
                None => return Err(TokenizeError::TrailingBackslash),
            },
            ' ' | '\t' => {
                if started {
                    args.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            '\n' => return Ok(Tokenized::NeedsShell("\n".into())),
            '#' if !started => return Ok(Tokenized::NeedsShell("#".into())),
            '~' if !started => return Ok(Tokenized::NeedsShell('~'.into())),
            '|' | '&' | ';' | '<' | '>' | '(' | ')' | '$' | '`' | '*' | '?' | '[' => {
                return Ok(Tokenized::NeedsShell(c.to_string()));
            }
            c => {
                started = true;
                current.push(c);
            }
        }
    }
    if started {
        args.push(current);
    }
    Ok(Tokenized::Args(args))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        match tokenize(s) {
            Ok(Tokenized::Args(a)) => a,
            other => panic!("expected args, got {other:?}"),
        }
    }

    #[test]
    fn splits_on_whitespace_and_honors_quotes() {
        assert_eq!(
            args("ffuf -u http://x -w '/a b/c.txt' -mr \"hello world\""),
            vec![
                "ffuf",
                "-u",
                "http://x",
                "-w",
                "/a b/c.txt",
                "-mr",
                "hello world"
            ]
        );
        assert_eq!(args("nmap\\ -X 1"), vec!["nmap -X", "1"]);
        assert!(args("   ").is_empty());
    }

    #[test]
    fn only_ascii_whitespace_separates_words_like_bin_sh() {
        assert_eq!(args("a\u{a0}b c\td"), vec!["a\u{a0}b", "c", "d"]);
        assert_eq!(args("a\u{2003}b"), vec!["a\u{2003}b"]);
    }

    #[test]
    fn quoted_operators_stay_literal() {
        assert_eq!(args("echo 'a|b' \"c;d\""), vec!["echo", "a|b", "c;d"]);
        assert_eq!(args("echo a#b"), vec!["echo", "a#b"]);
        assert_eq!(args("echo \"\\$HOME\""), vec!["echo", "$HOME"]);
    }

    #[test]
    fn unquoted_shell_syntax_is_rejected() {
        for s in [
            "a | b",
            "a>b",
            "a;b",
            "$HOME",
            "a && b",
            "x*",
            "~/wl",
            "a\nb",
            "# comment",
            "echo \"$HOME\"",
            "echo \"`date`\"",
        ] {
            assert!(
                matches!(tokenize(s), Ok(Tokenized::NeedsShell(_))),
                "{s} should need a shell"
            );
        }
    }

    #[test]
    fn broken_quotes_are_errors() {
        assert_eq!(tokenize("echo 'x"), Err(TokenizeError::UnbalancedQuote));
        assert_eq!(tokenize("echo \\"), Err(TokenizeError::TrailingBackslash));
    }
}
