//! A dialect with owned data, to send to a front end or into WebAssembly.

use domain::{DatabaseModel, Dialect, DriverKind, Function, LimitStyle};
use serde::{Deserialize, Serialize};

/// A database dialect with owned data, so it can cross the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialectInfo {
    pub kind: DriverKind,
    pub name: String,
    pub identifier_quote: char,
    pub quote_mixed_case: bool,
    pub limit_style: LimitStyle,
    pub databases: DatabaseModel,
    pub keywords: Vec<String>,
    pub functions: Vec<FunctionInfo>,
}

/// A built-in function with its signature, with owned data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionInfo {
    pub name: String,
    pub params: Vec<String>,
    pub returns: String,
}

impl DialectInfo {
    pub fn new(kind: DriverKind, dialect: &Dialect) -> Self {
        Self {
            kind,
            name: dialect.name.to_owned(),
            identifier_quote: dialect.identifier_quote,
            quote_mixed_case: dialect.quote_mixed_case,
            limit_style: dialect.limit_style,
            databases: dialect.databases,
            keywords: dialect.keywords.iter().map(|k| (*k).to_owned()).collect(),
            functions: dialect
                .functions
                .iter()
                .map(|f| FunctionInfo {
                    name: f.name.to_owned(),
                    params: f.params.iter().map(|p| (*p).to_owned()).collect(),
                    returns: f.returns.to_owned(),
                })
                .collect(),
        }
    }

    /// The dialect for the front end. `Dialect` holds `&'static` data, so each distinct dialect
    /// is leaked once and reused afterwards: memory is bounded by the number of distinct
    /// dialects the backend ever announces (a handful), not by the number of connections.
    pub fn into_dialect(self) -> (DriverKind, Dialect) {
        use std::sync::{Mutex, PoisonError};
        static KNOWN: Mutex<Vec<(DialectInfo, Dialect)>> = Mutex::new(Vec::new());

        let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, dialect)) = known.iter().find(|(info, _)| *info == self) {
            return (self.kind, *dialect);
        }
        fn leak(s: &str) -> &'static str {
            Box::leak(s.to_owned().into_boxed_str())
        }
        fn leak_all(items: &[String]) -> &'static [&'static str] {
            let items: Vec<&'static str> = items.iter().map(|s| leak(s)).collect();
            Box::leak(items.into_boxed_slice())
        }
        let functions: Vec<Function> = self
            .functions
            .iter()
            .map(|f| Function::new(leak(&f.name), leak_all(&f.params), leak(&f.returns)))
            .collect();
        let dialect = Dialect {
            name: Box::leak(self.name.clone().into_boxed_str()),
            identifier_quote: self.identifier_quote,
            quote_mixed_case: self.quote_mixed_case,
            limit_style: self.limit_style,
            databases: self.databases,
            keywords: leak_all(&self.keywords),
            functions: Box::leak(functions.into_boxed_slice()),
        };
        known.push((self.clone(), dialect));
        (self.kind, dialect)
    }
}
