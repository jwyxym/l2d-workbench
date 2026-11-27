use std::{
	collections::HashSet,
	sync::MutexGuard,
	thread,
	time::{Duration, Instant},
};
use axum::{
	extract::{ws::{Message, WebSocket, WebSocketUpgrade}, State},
	http::{header, HeaderMap, StatusCode},
	response::Response,
	Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use crate::{authorize, ApiError, AppState};

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
	fn GetAsyncKeyState(key: i32) -> i16;
}

#[cfg(windows)]
fn virtual_key(code: &str) -> Option<i32> {
	let bytes: &[u8] = code.as_bytes();
	if bytes.len() == 4 && code.starts_with("Key") && bytes[3].is_ascii_uppercase() { return Some(i32::from(bytes[3])); }
	if bytes.len() == 6 && code.starts_with("Digit") && bytes[5].is_ascii_digit() { return Some(i32::from(bytes[5])); }
	if bytes.len() == 7 && code.starts_with("Numpad") && bytes[6].is_ascii_digit() { return Some(0x60 + i32::from(bytes[6] - b'0')); }
	if let Some(number) = code.strip_prefix('F').and_then(|value: &str| value.parse::<i32>().ok()) { if (1..=24).contains(&number) { return Some(0x6f + number); } }
	match code {
		"ControlLeft" => Some(0xa2), "ControlRight" => Some(0xa3), "ShiftLeft" => Some(0xa0), "ShiftRight" => Some(0xa1),
		"AltLeft" => Some(0xa4), "AltRight" => Some(0xa5), "MetaLeft" => Some(0x5b), "MetaRight" => Some(0x5c),
		"Space" => Some(0x20), "Enter" => Some(0x0d), "NumpadEnter" => None, "Tab" => Some(0x09), "Escape" => Some(0x1b),
		"Backspace" => Some(0x08), "Delete" => Some(0x2e), "Insert" => Some(0x2d), "Home" => Some(0x24), "End" => Some(0x23),
		"PageUp" => Some(0x21), "PageDown" => Some(0x22), "ArrowLeft" => Some(0x25), "ArrowUp" => Some(0x26), "ArrowRight" => Some(0x27), "ArrowDown" => Some(0x28),
		"Minus" => Some(0xbd), "Equal" => Some(0xbb), "BracketLeft" => Some(0xdb), "BracketRight" => Some(0xdd), "Backslash" => Some(0xdc),
		"Semicolon" => Some(0xba), "Quote" => Some(0xde), "Backquote" => Some(0xc0), "Comma" => Some(0xbc), "Period" => Some(0xbe), "Slash" => Some(0xbf),
		"NumpadAdd" => Some(0x6b), "NumpadSubtract" => Some(0x6d), "NumpadMultiply" => Some(0x6a), "NumpadDivide" => Some(0x6f), "NumpadDecimal" => Some(0x6e),
		_ => None,
	}
}

#[cfg(windows)]
pub(crate) fn start_listener(state: AppState) {
	thread::spawn(move || {
		let mut active: HashSet<(String, usize)> = HashSet::new();
		loop {
			let capturing: bool = state.hotkey_capture.lock().map(|value: MutexGuard<'_, Option<Instant>>| value.map(|until: Instant| until > Instant::now()).unwrap_or(false)).unwrap_or(true);
			let settings: Value = state.hotkey_settings.lock().map(|value: MutexGuard<'_, Value>| value.clone()).unwrap_or(Value::Null);
			let mut next: HashSet<(String, usize)> = HashSet::new();
			if let Some(models) = settings.get("hotkeys").and_then(Value::as_object) {
				for (model, entries) in models {
					if let Some(entries) = entries.as_array() {
						for (index, entry) in entries.iter().enumerate() {
							let keys: Option<&Vec<Value>> = entry.get("keys").and_then(Value::as_array);
							let pressed: bool = entry.get("enabled").and_then(Value::as_bool) == Some(true) && keys.map(|keys: &Vec<Value>| !keys.is_empty() && keys.iter().all(|key: &Value| key.as_str().and_then(virtual_key).map(|key: i32| unsafe { GetAsyncKeyState(key) < 0 }).unwrap_or(false))).unwrap_or(false);
							let id: (String, usize) = (model.clone(), index);
							if pressed {
								next.insert(id.clone());
								if !capturing && !active.contains(&id) {
									if let Some(action) = entry.get("action").filter(|action: &&Value| action.is_object()) {
										let payload: String = json!({ "type": "hotkey", "model": model, "action": action }).to_string();
										let _: Result<usize, broadcast::error::SendError<String>> = state.hotkey_events.send(payload);
									}
								}
							}
						}
					}
				}
			}
			active = next;
			thread::sleep(Duration::from_millis(10));
		}
	});
}

#[cfg(not(windows))]
pub(crate) fn start_listener(_state: AppState) { eprintln!("系统全局热键目前只支持 Windows"); }

pub(crate) async fn socket(State(state): State<AppState>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Result<Response, ApiError> {
	let host: &str = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or("");
	let origin: &str = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()).unwrap_or("");
	if !(host.eq_ignore_ascii_case("127.0.0.1:17865") || host.eq_ignore_ascii_case("localhost:17865")) || !(origin.eq_ignore_ascii_case("http://127.0.0.1:17865") || origin.eq_ignore_ascii_case("http://localhost:17865")) { return Err((StatusCode::FORBIDDEN, "不支持的 WebSocket 来源".into())); }
	Ok(upgrade.on_upgrade(move |socket: WebSocket| stream(socket, state.hotkey_events.subscribe())))
}

async fn stream(mut socket: WebSocket, mut events: broadcast::Receiver<String>) {
	loop {
		tokio::select! {
			event = events.recv() => match event {
				Ok(payload) => if socket.send(Message::Text(payload.into())).await.is_err() { break; },
				Err(broadcast::error::RecvError::Lagged(_)) => continue,
				Err(broadcast::error::RecvError::Closed) => break,
			},
			message = socket.recv() => match message { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break, _ => {} },
		}
	}
}

#[derive(Deserialize)]
pub(crate) struct Trigger { model: String, action: Value }

pub(crate) async fn trigger(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<Trigger>) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	if request.model.len() > 4096 || !request.action.is_object() || request.action.to_string().len() > 4096 { return Err((StatusCode::BAD_REQUEST, "动作无效".into())); }
	let payload: String = json!({ "type": "hotkey", "model": request.model, "action": request.action }).to_string();
	let _: Result<usize, broadcast::error::SendError<String>> = state.hotkey_events.send(payload);
	Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub(crate) struct Capture { active: bool }

pub(crate) async fn capture(State(state): State<AppState>, headers: HeaderMap, Json(request): Json<Capture>) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut capture: MutexGuard<'_, Option<Instant>> = state.hotkey_capture.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "热键状态不可用".into()))?;
	*capture = if request.active { Some(Instant::now() + Duration::from_secs(30)) } else { None };
	Ok(StatusCode::NO_CONTENT)
}
