//! Presentation-only home abbreviation; operational paths never pass through here.
use std::path::Path;

pub fn text(input: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    abbreviate(input, Path::new(&home))
}

pub fn abbreviate(input: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    if home.is_empty() || home == "/" {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut block: Option<String> = None;
    for line in input.split_inclusive('\n') {
        let trimmed = line.trim().to_ascii_lowercase();
        if let Some(kind) = &block {
            out.push_str(line);
            if trimmed == format!("#+end_{kind}") {
                block = None;
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("#+begin_") {
            block = Some(rest.split_whitespace().next().unwrap_or("").to_owned());
            out.push_str(line);
            continue;
        }
        let mut pos = 0;
        while let Some(found) = line[pos..].find(home.as_ref()) {
            let at = pos + found;
            out.push_str(&line[pos..at]);
            let before = line[..at].chars().next_back();
            let after = line[at + home.len()..].chars().next();
            let left = before.is_none_or(|c| !c.is_alphanumeric() && !"_/~-".contains(c));
            let right = after.is_none_or(|c| "/ \t\r\n\"'[]},);:".contains(c));
            if left && right {
                out.push('~');
            } else {
                out.push_str(&home);
            }
            pos = at + home.len();
        }
        out.push_str(&line[pos..]);
    }
    out
}
