//! Markdown as servers write it, made ready to show.

/// `lines` without empty ones at the ends or two in a row, and with a rule
/// `width` cells wide for each thematic break. Code blocks stay as they are.
pub fn tidy(lines: &[String], width: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut fence: Option<String> = None;
    for line in lines {
        let line = line.trim_end_matches('\r');
        let ticks: String = line.trim_start().chars().take_while(|c| matches!(c, '`' | '~')).collect();
        match &fence {
            Some(open) => {
                if ticks.starts_with(open.as_str()) && line.trim() == ticks {
                    fence = None;
                }
                out.push(line.into());
                continue;
            },
            None if ticks.len() >= 3 => fence = Some(ticks),
            None => {},
        }
        if line.trim().is_empty() {
            if out.last().is_some_and(|l| !l.is_empty()) {
                out.push(String::new());
            }
        } else if is_rule(line) {
            // Underneath a text, `---` would make it a heading.
            out.push("─".repeat(width));
        } else {
            out.push(line.into());
        }
    }
    while out.last().is_some_and(|l| l.trim().is_empty()) {
        out.pop();
    }
    out
}

/// `---`, `***` or `___`.
fn is_rule(line: &str) -> bool {
    let mut chars = line.chars().filter(|c| !c.is_whitespace());
    let Some(first @ ('-' | '*' | '_')) = chars.next() else { return false };
    let mut n = 1;
    chars.all(|c| {
        n += 1;
        c == first
    }) && n >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tidied(text: &str) -> Vec<String> {
        tidy(&text.split('\n').map(String::from).collect::<Vec<_>>(), 3)
    }

    #[test]
    fn empty_lines_collapse_and_rules_are_drawn() {
        assert_eq!(tidied("\n\na\r\n\n\nb\n---\n* * *\n--\n\n"), ["a", "", "b", "───", "───", "--"]);
        assert_eq!(tidied("\n\n"), Vec::<String>::new());
    }

    #[test]
    fn code_blocks_stay_as_they_are() {
        let code = "```yaml\n---\n\n\na: 1\n```x\n```";
        assert_eq!(tidied(code), code.split('\n').collect::<Vec<_>>());
        assert_eq!(tidied("````\n```\n---\n````\n---"), ["````", "```", "---", "````", "───"]);
    }
}
