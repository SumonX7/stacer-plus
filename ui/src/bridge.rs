use std::cell::RefCell;

use js_sys::{Function, Object, Promise, Reflect};
use serde::de::DeserializeOwned;
use serde::Serialize;
use stacer_plus_shared::IpcError;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI_INTERNALS__"], js_name = invoke, catch)]
    fn raw_invoke(command: &str, args: JsValue) -> Result<Promise, JsValue>;
}

type BridgeClosure = Closure<dyn FnMut(JsValue, JsValue)>;

thread_local! {
    static BRIDGE_CLOSURE: RefCell<Option<BridgeClosure>> = const { RefCell::new(None) };
}

pub fn has_backend() -> bool {
    let global: JsValue = js_sys::global().into();
    Reflect::get(&global, &JsValue::from_str("__TAURI_INTERNALS__"))
        .map(|value| !value.is_undefined() && !value.is_null())
        .unwrap_or(false)
}

pub fn empty_args() -> JsValue {
    Object::new().into()
}

pub fn args<T: Serialize>(value: &T) -> JsValue {
    serde_wasm_bindgen::to_value(value).unwrap_or_else(|_| Object::new().into())
}

pub async fn call<T: DeserializeOwned>(command: &str, payload: JsValue) -> Result<T, IpcError> {
    if !has_backend() {
        return Err(IpcError::new(
            "bridge_unavailable",
            "Stacer Plus's Rust service is not connected. Open the Stacer Plus desktop app to manage this system.",
        ));
    }
    let promise = raw_invoke(command, payload).map_err(error_from_js)?;
    match JsFuture::from(promise).await {
        Ok(value) => serde_wasm_bindgen::from_value(value).map_err(|error| {
            IpcError::new(
                "decode_failed",
                "Stacer Plus received an unexpected reply from its Rust service.",
            )
            .with_detail(error.to_string())
        }),
        Err(value) => Err(error_from_js(value)),
    }
}

pub async fn call_ok(command: &str, payload: JsValue) -> Result<(), IpcError> {
    if !has_backend() {
        return Err(IpcError::new(
            "bridge_unavailable",
            "Stacer Plus's Rust service is not connected. Open the Stacer Plus desktop app to manage this system.",
        ));
    }
    let promise = raw_invoke(command, payload).map_err(error_from_js)?;
    match JsFuture::from(promise).await {
        Ok(_) => Ok(()),
        Err(value) => Err(error_from_js(value)),
    }
}

fn error_from_js(value: JsValue) -> IpcError {
    if let Ok(error) = serde_wasm_bindgen::from_value::<IpcError>(value.clone()) {
        if !error.message.is_empty() {
            return error;
        }
    }
    let message = value
        .as_string()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "Stacer Plus's Rust service reported an error.".to_string());
    IpcError::new("backend_error", message)
}

/// Registers the single bridge the Rust backend calls for native menu and close events.
pub fn install_bridge<F>(handler: F)
where
    F: Fn(String, String) + 'static,
{
    let closure =
        Closure::<dyn FnMut(JsValue, JsValue)>::new(move |channel: JsValue, payload: JsValue| {
            handler(
                channel.as_string().unwrap_or_default(),
                payload.as_string().unwrap_or_default(),
            );
        });
    let global: JsValue = js_sys::global().into();
    let _ = Reflect::set(
        &global,
        &JsValue::from_str("__stacerPlusBridge"),
        closure.as_ref().unchecked_ref::<Function>(),
    );
    BRIDGE_CLOSURE.with(|slot| {
        *slot.borrow_mut() = Some(closure);
    });
}
