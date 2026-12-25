//! The `wasm-bindgen` face of [`crate::SqlEngine`]. Errors become JavaScript exceptions.

use wasm_bindgen::prelude::{JsError, wasm_bindgen};

#[wasm_bindgen(js_name = SqlEngine)]
pub struct JsSqlEngine(crate::SqlEngine);

fn thrown<T>(result: Result<T, String>) -> Result<T, JsError> {
    result.map_err(|e| JsError::new(&e))
}

#[wasm_bindgen(js_class = SqlEngine)]
impl JsSqlEngine {
    #[wasm_bindgen(constructor)]
    pub fn new(dialect: &str) -> Result<JsSqlEngine, JsError> {
        thrown(crate::SqlEngine::new(dialect)).map(JsSqlEngine)
    }

    #[wasm_bindgen(js_name = loadSchema)]
    pub fn load_schema(&mut self, schema: &str) -> Result<(), JsError> {
        thrown(self.0.load_schema(schema))
    }

    #[wasm_bindgen(js_name = setRecent)]
    pub fn set_recent(&mut self, queries: &str) -> Result<(), JsError> {
        thrown(self.0.set_recent(queries))
    }

    pub fn complete(&self, request: &str) -> Result<String, JsError> {
        thrown(self.0.complete(request))
    }

    #[wasm_bindgen(js_name = signatureHelp)]
    pub fn signature_help(&self, request: &str) -> Result<String, JsError> {
        thrown(self.0.signature_help(request))
    }

    pub fn diagnose(&self, request: &str) -> Result<String, JsError> {
        thrown(self.0.diagnose(request))
    }

    pub fn highlight(&self, sql: &str) -> Result<String, JsError> {
        thrown(self.0.highlight(sql))
    }

    #[wasm_bindgen(js_name = quoteIdentifier)]
    pub fn quote_identifier(&self, name: &str) -> String {
        self.0.quote_identifier(name)
    }

    #[wasm_bindgen(js_name = editableSource)]
    pub fn editable_source(
        &self,
        sql: &str,
        default_schema: Option<String>,
    ) -> Result<String, JsError> {
        thrown(self.0.editable_source(sql, default_schema))
    }

    pub fn classify(&self, sql: &str) -> Result<String, JsError> {
        thrown(self.0.classify(sql))
    }
}
