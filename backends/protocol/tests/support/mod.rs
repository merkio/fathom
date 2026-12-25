//! Reads the Rust definitions of the messages and writes them as TypeScript, following what
//! serde does with them. It understands only what the messages use, and stops at anything else,
//! so a new construct cannot be translated wrongly without anyone noticing.
// Shared by two test programs, each using a part of it.
#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write;
use std::path::{Path, PathBuf};

use syn::punctuated::Punctuated;
use syn::{Attribute, Expr, Fields, GenericArgument, Item, Lit, Meta, PathArguments, Token, Type};

/// Where types that cross a process boundary are defined, from the workspace root.
const SOURCES: &[&str] = &[
    "core/domain/src",
    "core/ports/src",
    "core/application/src",
    "core/sql-tools/src",
    "ui/client-core/src",
    "backends/protocol/src",
    "apps/sql-wasm/src",
];

/// 64-bit fields that are numbers on purpose: identifiers, positions in a text and indexes,
/// which stay far below 2^53. Every other 64-bit field must be written as text.
const SMALL: &[&str] = &[
    "SessionId.0",
    "TabId.0",
    "JobId.0",
    "AiId.0",
    "Command::InlineSuggest.cursor",
    "CompletionRequest.cursor",
    "SignatureHelp.active",
];

pub enum Definition {
    Struct(syn::ItemStruct),
    Enum(syn::ItemEnum),
}

pub struct Sources {
    types: BTreeMap<String, Vec<(PathBuf, Definition)>>,
}

fn rust_files(dir: &Path, into: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            rust_files(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            into.push(path);
        }
    }
}

fn derives_serde(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|a| {
        a.path().is_ident("derive")
            && a.meta.require_list().is_ok_and(|l| {
                let text = l.tokens.to_string();
                text.contains("Serialize") || text.contains("Deserialize")
            })
    })
}

pub fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

impl Sources {
    pub fn read() -> Self {
        let mut types: BTreeMap<String, Vec<(PathBuf, Definition)>> = BTreeMap::new();
        for dir in SOURCES {
            let mut files = Vec::new();
            rust_files(&workspace().join(dir), &mut files);
            for file in files {
                let text = std::fs::read_to_string(&file).expect("read a source file");
                let parsed = syn::parse_file(&text)
                    .unwrap_or_else(|e| panic!("{} does not parse: {e}", file.display()));
                // Top-level items only: test modules and other nested ones are not messages.
                for item in parsed.items {
                    let (name, definition) = match item {
                        Item::Struct(s) if derives_serde(&s.attrs) => {
                            (s.ident.to_string(), Definition::Struct(s))
                        }
                        Item::Enum(e) if derives_serde(&e.attrs) => {
                            (e.ident.to_string(), Definition::Enum(e))
                        }
                        _ => continue,
                    };
                    types
                        .entry(name)
                        .or_default()
                        .push((file.clone(), definition));
                }
            }
        }
        Self { types }
    }

    fn find(&self, name: &str) -> &Definition {
        match self.types.get(name).map(Vec::as_slice) {
            Some([(_, one)]) => one,
            Some(several) => panic!(
                "`{name}` is defined more than once: {:?}",
                several.iter().map(|(p, _)| p).collect::<Vec<_>>()
            ),
            None => panic!("no serialisable type `{name}` in {SOURCES:?}"),
        }
    }

    /// The names of an enum's variants, as they are written in JSON.
    pub fn variants(&self, name: &str) -> Vec<String> {
        let Definition::Enum(e) = self.find(name) else {
            panic!("`{name}` is not an enum");
        };
        e.variants.iter().map(|v| v.ident.to_string()).collect()
    }
}

#[derive(Default)]
struct SerdeAttributes {
    with: Option<String>,
    rename: Option<String>,
    rename_all: Option<String>,
}

fn serde_attributes(attributes: &[Attribute], at: &str) -> SerdeAttributes {
    let mut found = SerdeAttributes::default();
    for attribute in attributes.iter().filter(|a| a.path().is_ident("serde")) {
        let metas = attribute
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .unwrap_or_else(|e| panic!("{at}: {e}"));
        for meta in metas {
            let name = meta.path().get_ident().map(ToString::to_string);
            let value = || match &meta {
                Meta::NameValue(nv) => match &nv.value {
                    Expr::Lit(syn::ExprLit {
                        lit: Lit::Str(s), ..
                    }) => Some(s.value()),
                    _ => panic!("{at}: a serde attribute without a string"),
                },
                _ => None,
            };
            match name.as_deref() {
                Some("with") => found.with = value(),
                Some("rename") => found.rename = value(),
                Some("rename_all") => found.rename_all = value(),
                // Who may leave a field out does not change what is written. `serialize_with`
                // is only used to leave out what cannot be written.
                Some("default" | "serialize_with") => {}
                other => panic!("{at}: the generator does not know serde({other:?})"),
            }
        }
    }
    found
}

fn docs(attributes: &[Attribute], indent: &str) -> String {
    let lines: Vec<String> = attributes
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            Meta::NameValue(nv) => match &nv.value {
                Expr::Lit(syn::ExprLit {
                    lit: Lit::Str(s), ..
                }) => Some(s.value().trim().replace("*/", "* /")),
                _ => None,
            },
            _ => None,
        })
        .collect();
    match lines.as_slice() {
        [] => String::new(),
        [one] => format!("{indent}/** {one} */\n"),
        many => {
            let mut out = format!("{indent}/**\n");
            for line in many {
                let _ = writeln!(
                    out,
                    "{indent} *{}{line}",
                    if line.is_empty() { "" } else { " " }
                );
            }
            let _ = writeln!(out, "{indent} */");
            out
        }
    }
}

struct Writer<'a> {
    sources: &'a Sources,
    wanted: VecDeque<String>,
    written: BTreeSet<String>,
}

impl Writer<'_> {
    fn named(&mut self, name: &str) -> String {
        if self.written.insert(name.to_owned()) {
            self.wanted.push_back(name.to_owned());
        }
        name.to_owned()
    }

    /// `owner` is `Type.field`, which decides whether a 64-bit number may stay one.
    fn type_of(&mut self, ty: &Type, owner: &str) -> String {
        match ty {
            Type::Tuple(t) if t.elems.is_empty() => "null".into(),
            Type::Tuple(t) => {
                let parts: Vec<String> = t.elems.iter().map(|e| self.type_of(e, owner)).collect();
                format!("[{}]", parts.join(", "))
            }
            Type::Path(p) => {
                let segment = p.path.segments.last().expect("a path has a segment");
                let name = segment.ident.to_string();
                let arguments: Vec<&Type> = match &segment.arguments {
                    PathArguments::AngleBracketed(a) => a
                        .args
                        .iter()
                        .filter_map(|a| match a {
                            GenericArgument::Type(t) => Some(t),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let one = |i: usize, w: &mut Self| w.type_of(arguments[i], owner);
                match name.as_str() {
                    "String" | "str" | "char" | "PathBuf" | "Uuid" => "string".into(),
                    "bool" => "boolean".into(),
                    "u8" | "u16" | "u32" | "i8" | "i16" | "i32" | "f32" => "number".into(),
                    "u64" | "i64" | "usize" => {
                        assert!(
                            SMALL.contains(&owner),
                            "{owner} is a 64-bit number: write it as text \
                             (`domain::wire::text`), or list it as small in the generator"
                        );
                        "number".into()
                    }
                    "Box" => one(0, self),
                    "Vec" => {
                        let inner = one(0, self);
                        if inner.contains(' ') {
                            format!("({inner})[]")
                        } else {
                            format!("{inner}[]")
                        }
                    }
                    "Option" => format!("{} | null", one(0, self)),
                    "BTreeMap" | "HashMap" => format!("Record<string, {}>", one(1, self)),
                    "Result" => format!("Result<{}, {}>", one(0, self), one(1, self)),
                    "Range" => "Range".into(),
                    "Duration" => "Duration".into(),
                    "SystemTime" => "SystemTime".into(),
                    _ => self.named(&name),
                }
            }
            _ => panic!("{owner}: a type the generator does not know"),
        }
    }

    fn field(&mut self, field: &syn::Field, owner: &str) -> String {
        match serde_attributes(&field.attrs, owner).with.as_deref() {
            None => self.type_of(&field.ty, owner),
            Some("domain::wire::text" | "crate::wire::text" | "crate::wire::text_or_number") => {
                "Int64".into()
            }
            Some("domain::wire::optional_text" | "crate::wire::optional_text") => {
                "Int64 | null".into()
            }
            Some("crate::wire::float") => "Float".into(),
            Some("crate::wire::base64") => "Base64".into(),
            Some("application::secret_wire::one" | "secret_wire::one") => "string".into(),
            Some("application::secret_wire::option") => "string | null".into(),
            Some("crate::secret_wire::map") => "Record<string, string>".into(),
            Some(other) => panic!("{owner}: the generator does not know `{other}`"),
        }
    }

    fn object(&mut self, fields: &syn::FieldsNamed, owner: &str, indent: &str) -> String {
        let mut out = String::from("{\n");
        for field in &fields.named {
            let name = field.ident.as_ref().expect("named").to_string();
            let owner = format!("{owner}.{name}");
            let written = serde_attributes(&field.attrs, &owner)
                .rename
                .unwrap_or(name);
            out.push_str(&docs(&field.attrs, &format!("{indent}  ")));
            let ty = self.field(field, &owner);
            let _ = writeln!(out, "{indent}  {written}: {ty};");
        }
        let _ = write!(out, "{indent}}}");
        out
    }

    fn definition(&mut self, name: &str) -> String {
        let sources = self.sources;
        match sources.find(name) {
            Definition::Struct(s) => {
                serde_attributes(&s.attrs, name);
                let body = match &s.fields {
                    Fields::Named(fields) => self.object(fields, name, ""),
                    Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                        self.field(&fields.unnamed[0], &format!("{name}.0"))
                    }
                    _ => panic!("{name}: a struct the generator does not know"),
                };
                format!("{}export type {name} = {body};\n", docs(&s.attrs, ""))
            }
            Definition::Enum(e) => {
                let rule = serde_attributes(&e.attrs, name).rename_all;
                let mut out = docs(&e.attrs, "");
                let _ = write!(out, "export type {name} =");
                for variant in &e.variants {
                    let ident = variant.ident.to_string();
                    let owner = format!("{name}::{ident}");
                    let written = serde_attributes(&variant.attrs, &owner)
                        .rename
                        .unwrap_or_else(|| match rule.as_deref() {
                            None => ident.clone(),
                            Some("snake_case") => snake_case(&ident),
                            Some(other) => panic!("{owner}: rename_all = {other}"),
                        });
                    let docs = docs(&variant.attrs, "  ");
                    let shape = match &variant.fields {
                        Fields::Unit => format!("\"{written}\""),
                        Fields::Unnamed(f) if f.unnamed.len() == 1 => {
                            format!("{{ {written}: {} }}", self.field(&f.unnamed[0], &owner))
                        }
                        Fields::Unnamed(f) => {
                            let parts: Vec<String> =
                                f.unnamed.iter().map(|f| self.field(f, &owner)).collect();
                            format!("{{ {written}: [{}] }}", parts.join(", "))
                        }
                        Fields::Named(f) => {
                            format!("{{ {written}: {} }}", self.object(f, &owner, "  "))
                        }
                    };
                    let _ = write!(out, "\n{docs}  | {shape}");
                }
                out.push_str(";\n");
                out
            }
        }
    }
}

fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

const PREAMBLE: &str = r#"// Generated from the Rust types of the wire protocol. Do not edit:
// FATHOM_UPDATE=1 cargo test -p protocol
//
// Numbers: a 64-bit integer that is data (a cell, a count, a size) is an `Int64` string of
// digits; use `BigInt` for arithmetic. Identifiers, positions and time parts are numbers.
// Secrets (passwords, keys, the token) only ever travel from the front end.
//
// Offsets: in messages to and from the server they count UTF-8 bytes (`InlineSuggest.cursor`,
// the range of an inline suggestion). To and from the `sql-wasm` module (`CompletionRequest`,
// `Completion`, `SignatureHelp`, `Diagnostic`, `HighlightSpan`) they count UTF-16 code units,
// whatever the comments on those types say.

/** A 64-bit integer as a string of decimal digits. */
export type Int64 = string;
/** A float; JSON has no NaN or infinity, so those are strings. */
export type Float = number | "NaN" | "Infinity" | "-Infinity";
/** Bytes as standard, padded base64. */
export type Base64 = string;
export type Result<T, E> = { Ok: T } | { Err: E };
/** A half-open range of offsets. */
export type Range = { start: number; end: number };
export type Duration = { secs: number; nanos: number };
/** An instant, counted from 1970-01-01T00:00:00Z. */
export type SystemTime = { secs_since_epoch: number; nanos_since_epoch: number };
"#;

/// The TypeScript of the roots and everything they refer to, in the order first met.
pub fn typescript(sources: &Sources, roots: &[&str], version: u32) -> String {
    let mut writer = Writer {
        sources,
        wanted: VecDeque::new(),
        written: BTreeSet::new(),
    };
    for root in roots {
        writer.named(root);
    }
    let mut out = String::from(PREAMBLE);
    let _ = writeln!(out, "\nexport const PROTOCOL_VERSION = {version};");
    while let Some(name) = writer.wanted.pop_front() {
        out.push('\n');
        out.push_str(&writer.definition(&name));
    }
    out
}

/// Compares with the checked-in file, or rewrites it when `FATHOM_UPDATE` is set.
pub fn golden(path: &str, expected: &str) {
    let file = workspace().join(path);
    if std::env::var_os("FATHOM_UPDATE").is_some() {
        std::fs::create_dir_all(file.parent().expect("a parent")).expect("create the folder");
        std::fs::write(&file, expected).expect("write");
        return;
    }
    let found = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        found.replace("\r\n", "\n") == expected,
        "{path} is out of date: run `FATHOM_UPDATE=1 cargo test -p protocol` and commit the result"
    );
}
