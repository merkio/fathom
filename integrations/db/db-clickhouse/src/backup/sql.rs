//! Just enough of ClickHouse's SQL to move a definition to another database: names and strings,
//! as the server writes them in `create_table_query`.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    /// A name, bare or quoted: what it stands for.
    Name(String),
    Text(String),
    Symbol(char),
}

#[derive(Debug, Clone)]
pub(super) struct Token {
    pub kind: Kind,
    pub span: Range<usize>,
}

pub(super) fn quote(name: &str) -> String {
    format!("`{}`", name.replace('\\', "\\\\").replace('`', "\\`"))
}

fn text_literal(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub(super) fn tokens(sql: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = sql.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let kind = if c.is_whitespace() {
            continue;
        } else if matches!(c, '`' | '"' | '\'') {
            let mut value = String::new();
            while let Some((_, next)) = chars.next() {
                if next == '\\' {
                    if let Some((_, escaped)) = chars.next() {
                        value.push(match escaped {
                            'n' => '\n',
                            't' => '\t',
                            'r' => '\r',
                            '0' => '\0',
                            other => other,
                        });
                    }
                } else if next == c {
                    // A doubled quote stands for itself.
                    if chars.peek().is_some_and(|(_, n)| *n == c) {
                        chars.next();
                        value.push(c);
                    } else {
                        break;
                    }
                } else {
                    value.push(next);
                }
            }
            if c == '\'' {
                Kind::Text(value)
            } else {
                Kind::Name(value)
            }
        } else if c.is_alphanumeric() || c == '_' {
            let mut value = c.to_string();
            while let Some((_, next)) = chars.peek() {
                if !(next.is_alphanumeric() || *next == '_') {
                    break;
                }
                value.push(*next);
                chars.next();
            }
            Kind::Name(value)
        } else {
            Kind::Symbol(c)
        };
        let end = chars.peek().map_or(sql.len(), |(at, _)| *at);
        out.push(Token {
            kind,
            span: start..end,
        });
    }
    out
}

fn name(token: Option<&Token>) -> Option<&str> {
    match token.map(|t| &t.kind) {
        Some(Kind::Name(n)) => Some(n),
        _ => None,
    }
}

fn symbol(token: Option<&Token>, c: char) -> bool {
    matches!(token.map(|t| &t.kind), Some(Kind::Symbol(s)) if *s == c)
}

/// The objects of `database` a definition mentions, over-approximated: used only for order.
pub(super) fn references(sql: &str, database: &str, objects: &[&str]) -> Vec<String> {
    let tokens = tokens(sql);
    let mut found = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match &token.kind {
            Kind::Name(n) if n == database && symbol(tokens.get(i + 1), '.') => {
                if let Some(object) = name(tokens.get(i + 2)) {
                    found.push(object.to_owned());
                }
            }
            Kind::Text(t) => {
                let t = t
                    .strip_prefix(database)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .unwrap_or(t);
                if objects.contains(&t) {
                    found.push(t.to_owned());
                }
            }
            _ => {}
        }
    }
    found
}

/// Whether the text at `i` is the database argument of an engine or of a dictionary source.
fn names_a_database(tokens: &[Token], i: usize) -> bool {
    let before = |n: usize| i.checked_sub(n).and_then(|at| tokens.get(at));
    // `SOURCE(CLICKHOUSE(... DB 'x'))`
    if name(before(1)).is_some_and(|n| n.eq_ignore_ascii_case("db")) {
        return true;
    }
    // `Merge('x', ...)`, `Buffer('x', ...)`
    if symbol(before(1), '(') && matches!(name(before(2)), Some("Merge" | "Buffer")) {
        return true;
    }
    // `Distributed('cluster', 'x', ...)`
    symbol(before(1), ',') && symbol(before(3), '(') && name(before(4)) == Some("Distributed")
}

/// The definition with every mention of database `from` saying `to`.
pub(super) fn rename_database(sql: &str, from: &str, to: &str) -> String {
    if from == to {
        return sql.to_owned();
    }
    let tokens = tokens(sql);
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match &token.kind {
            Kind::Name(n)
                if n == from
                    && symbol(tokens.get(i + 1), '.')
                    && !i.checked_sub(1).is_some_and(|p| symbol(tokens.get(p), '.')) =>
            {
                edits.push((token.span.clone(), quote(to)));
            }
            Kind::Text(t) if t == from && names_a_database(&tokens, i) => {
                edits.push((token.span.clone(), text_literal(to)));
            }
            // `dictGet('x.dictionary', ...)`
            Kind::Text(t) => {
                let function = i.checked_sub(2).and_then(|at| name(tokens.get(at)));
                if let Some(rest) = t.strip_prefix(from).and_then(|r| r.strip_prefix('.'))
                    && function
                        .is_some_and(|f| f.starts_with("dictGet") || f.starts_with("joinGet"))
                {
                    edits.push((token.span.clone(), text_literal(&format!("{to}.{rest}"))));
                }
            }
            _ => {}
        }
    }
    let mut out = String::with_capacity(sql.len());
    let mut at = 0;
    for (span, replacement) in edits {
        // The span ends where the next token starts, so keep the space in between.
        let raw = &sql[span.clone()];
        let end = span.start + raw.trim_end().len();
        out.push_str(&sql[at..span.start]);
        out.push_str(&replacement);
        at = end;
    }
    out.push_str(&sql[at..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_definition_moves_to_another_database_and_nothing_else_changes() {
        for (before, after) in [
            (
                "CREATE TABLE `a b\"c`.`--t` (`a` Int32) ENGINE = Log",
                "CREATE TABLE `new`.`--t` (`a` Int32) ENGINE = Log",
            ),
            (
                "CREATE VIEW shop.v AS SELECT shop.t.a, 'shop' FROM shop.t",
                "CREATE VIEW `new`.v AS SELECT `new`.t.a, 'shop' FROM `new`.t",
            ),
            (
                "ENGINE = Distributed('shop', 'shop', 'shop')",
                "ENGINE = Distributed('shop', 'new', 'shop')",
            ),
            (
                "SOURCE(CLICKHOUSE(TABLE 'shop' DB 'shop' PASSWORD '[HIDDEN]'))",
                "SOURCE(CLICKHOUSE(TABLE 'shop' DB 'new' PASSWORD '[HIDDEN]'))",
            ),
            (
                "ENGINE = Merge('shop', '^t') , dictGet('shop.d', 'x', a)",
                "ENGINE = Merge('new', '^t') , dictGet('new.d', 'x', a)",
            ),
        ] {
            let from = if before.contains("a b") {
                "a b\"c"
            } else {
                "shop"
            };
            assert_eq!(rename_database(before, from, "new"), after, "{before}");
        }
        assert_eq!(rename_database("x.shop.y", "shop", "new"), "x.shop.y");
    }

    #[test]
    fn what_a_definition_mentions_is_found() {
        let objects = ["t", "d", "u"];
        let sql = "CREATE VIEW shop.v AS SELECT dictGet('shop.d', 'x', a) FROM shop.`t`, other.u";
        assert_eq!(references(sql, "shop", &objects), ["v", "d", "t"]);
    }

    #[test]
    fn quoting_survives_the_tokenizer() {
        for name in ["a`b", "a\\b", "a'b\"c", "--x", "é ü"] {
            let found = tokens(&quote(name));
            assert_eq!(found[0].kind, Kind::Name(name.to_owned()), "{name}");
            assert_eq!(found.len(), 1);
        }
    }
}
