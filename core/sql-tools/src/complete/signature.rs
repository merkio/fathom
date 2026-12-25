//! Signature help: which function call the cursor is in, and at which argument.

use std::ops::Range;

use domain::{Dialect, Function};

use super::{CompletionRequest, Engine, SignatureHelp, clamp};
use crate::lexer::{Token, TokenKind, tokenize_editor};

pub(super) fn function<'d>(dialect: &'d Dialect, name: &str) -> Option<&'d Function> {
    let functions: &'d [Function] = dialect.functions;
    functions
        .iter()
        .find(|f| f.name == name)
        .or_else(|| functions.iter().find(|f| f.name.eq_ignore_ascii_case(name)))
}

/// `name(a, b) -> type`, and where each parameter is in it.
pub(super) fn label(f: &Function) -> (String, Vec<Range<usize>>) {
    let mut label = format!("{}(", f.name);
    let mut ranges = Vec::new();
    for (i, p) in f.params.iter().enumerate() {
        if i > 0 {
            label.push_str(", ");
        }
        ranges.push(label.len()..label.len() + p.len());
        label.push_str(p);
    }
    label.push_str(") -> ");
    label.push_str(f.returns);
    (label, ranges)
}

pub(super) fn signature_help(
    engine: &Engine,
    request: &CompletionRequest,
) -> Option<SignatureHelp> {
    let sql = request.sql.as_str();
    let cursor = clamp(sql, request.cursor);
    let tokens = tokenize_editor(sql, &engine.dialect);
    let before: Vec<&Token> = tokens
        .iter()
        .filter(|t| t.is_significant() && t.range.start < cursor)
        .collect();
    let mut depth = 0usize;
    let mut commas = 0usize;
    for (i, t) in before.iter().enumerate().rev() {
        match t.text(sql) {
            ";" => break,
            ")" => depth += 1,
            "(" if depth > 0 => depth -= 1,
            "," if depth == 0 => commas += 1,
            "(" => {
                let name = i
                    .checked_sub(1)
                    .map(|p| before[p])
                    .filter(|t| t.kind == TokenKind::Word);
                if let Some(f) = name.and_then(|t| function(&engine.dialect, t.text(sql))) {
                    let (label, params) = label(f);
                    let repeats = f.params.last().is_some_and(|p| p.ends_with("..."));
                    let active = if commas < params.len() {
                        Some(commas)
                    } else if repeats {
                        params.len().checked_sub(1)
                    } else {
                        None
                    };
                    return Some(SignatureHelp {
                        label,
                        params,
                        active: active.filter(|_| !params_empty(f)),
                    });
                }
                if let Some(help) = values_help(&before, i, sql, commas) {
                    return Some(help);
                }
                // A tuple or grouping: the call may be further out.
                commas = 0;
            }
            w if w.eq_ignore_ascii_case("SELECT") && depth == 0 => break,
            _ => {}
        }
    }
    None
}

fn params_empty(f: &Function) -> bool {
    f.params.is_empty()
}

/// Inside a row of `VALUES`, the columns of the `INSERT` are the parameters.
fn values_help(before: &[&Token], open: usize, sql: &str, commas: usize) -> Option<SignatureHelp> {
    let word = |i: usize, w: &str| before[i].text(sql).eq_ignore_ascii_case(w);
    // Back over earlier rows to `VALUES`.
    let mut i = open.checked_sub(1)?;
    while before[i].text(sql) == "," {
        let mut depth = 0usize;
        i = i.checked_sub(1)?;
        loop {
            match before[i].text(sql) {
                ")" => depth += 1,
                "(" => depth = depth.checked_sub(1)?,
                _ => {}
            }
            i = i.checked_sub(1)?;
            if depth == 0 {
                break;
            }
        }
    }
    if !word(i, "VALUES") || before.get(i.checked_sub(1)?)?.text(sql) != ")" {
        return None;
    }
    let mut columns = Vec::new();
    let mut i = i - 2;
    while before[i].text(sql) != "(" {
        if before[i].text(sql) != "," {
            columns.push(before[i].text(sql));
        }
        i = i.checked_sub(1)?;
    }
    columns.reverse();
    let mut label = "VALUES (".to_owned();
    let mut params = Vec::new();
    for (n, c) in columns.iter().enumerate() {
        if n > 0 {
            label.push_str(", ");
        }
        params.push(label.len()..label.len() + c.len());
        label.push_str(c);
    }
    label.push(')');
    Some(SignatureHelp {
        label,
        active: (commas < params.len()).then_some(commas),
        params,
    })
}
