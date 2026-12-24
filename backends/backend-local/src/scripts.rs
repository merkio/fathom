//! Saving, listing, opening and deleting SQL scripts on a storage.

use std::sync::Arc;

use application::error::UseCaseError;
use application::ports::FileStorage;
use application::usecases::Scripts;
use client_core::Event;

use super::{Shared, text};

fn storage(sh: &Shared, name: &str) -> Result<Arc<dyn FileStorage>, String> {
    sh.use_cases
        .destinations
        .get(name)
        .ok_or_else(|| format!("`{name}` is not a configured destination."))
}

/// Logs that something happened, without names or content.
fn logged<T>(what: &str, result: Result<T, UseCaseError>) -> Result<T, String> {
    tracing::info!(ok = result.is_ok(), "{what}");
    result.map_err(text)
}

pub(super) async fn save(sh: &Shared, destination: &str, folder: &str, name: &str, sql: &str) {
    let result = match storage(sh, destination) {
        Ok(s) => logged(
            "script saved",
            Scripts.save(s.as_ref(), folder, name, sql).await,
        ),
        Err(e) => Err(e),
    };
    sh.emit(Event::ScriptSaved(result));
}

pub(super) async fn list(sh: &Shared, destination: String) {
    let result = match storage(sh, &destination) {
        Ok(s) => logged("scripts listed", Scripts.list(s.as_ref()).await),
        Err(e) => Err(e),
    };
    sh.emit(Event::Scripts {
        destination,
        result,
    });
}

pub(super) async fn open(sh: &Shared, destination: String, path: String) {
    let result = match storage(sh, &destination) {
        Ok(s) => logged("script opened", Scripts.open(s.as_ref(), &path).await),
        Err(e) => Err(e),
    };
    sh.emit(Event::ScriptOpened {
        destination,
        path,
        result,
    });
}

pub(super) async fn delete(sh: &Shared, destination: String, path: String) {
    let result = match storage(sh, &destination) {
        Ok(s) => logged("script deleted", Scripts.delete(s.as_ref(), &path).await),
        Err(e) => Err(e),
    };
    sh.emit(Event::ScriptDeleted {
        destination,
        path,
        result,
    });
}
