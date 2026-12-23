//! The factory twin for a browser. It is the same engine that the server runs.

use factory_twin::Twin;
use wasm_bindgen::prelude::wasm_bindgen;

#[wasm_bindgen]
#[derive(Default)]
pub struct Engine {
    site: Option<Twin>,
}

#[wasm_bindgen]
impl Engine {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the method and its parameters as JSON, and returns
    /// `{"ok": ...}` or `{"error": "..."}`, see [`Twin::call`].
    pub fn call(&mut self, method: &str, params: &str) -> String {
        let answer = serde_json::from_str(params)
            .map_err(|e| format!("The request is not JSON: {e}"))
            .and_then(|p| Twin::call(&mut self.site, method, p).map_err(|e| e.to_string()));
        match answer {
            Ok(v) => serde_json::json!({ "ok": v }),
            Err(e) => serde_json::json!({ "error": e }),
        }
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_and_errors_are_both_json() {
        let mut engine = Engine::new();
        assert!(engine.call("state", "{}").contains("no scan"));
        assert!(engine.call("state", "{").contains("not JSON"));
    }
}
