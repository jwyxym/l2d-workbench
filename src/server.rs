use std::time::Duration;
use axum::{extract::{ws::{Message, WebSocket, WebSocketUpgrade}, State}, http::{header, HeaderMap, StatusCode}, response::{IntoResponse, Response}, routing::{get, post}, Router};
use serde_json::{json, Value};
use tokio::sync::watch;
use crate::{hotkeys, models, settings, state::{AppState, FrameResponse}, tracking, ApiError, FRONTEND};

pub(crate) fn router(state: AppState) -> Router {
	Router::new()
		.route("/", get(index))
		.route("/index.html", get(index))
		.route("/render.html", get(index))
		.route("/api/settings", get(settings::get).put(settings::put))
		.route("/api/cameras", get(tracking::list_cameras))
		.route("/api/models", get(models::list_models))
		.route("/api/model-resources", get(models::model_resources))
		.route("/api/frame", get(tracking::frame))
		.route("/api/frame/ws", get(frame_socket))
		.route("/api/hotkeys/ws", get(hotkeys::socket))
		.route("/api/hotkeys/trigger", post(hotkeys::trigger))
		.route("/api/hotkeys/capture", post(hotkeys::capture))
		.route("/api/start", post(tracking::start))
		.route("/api/stop", post(tracking::stop))
		.route("/api/calibrate", post(tracking::calibrate))
		.route("/api/reset-calibration", post(tracking::reset_calibration))
		.route("/models/{*path}", get(models::model_file))
		.with_state(state)
}

pub(crate) fn authorize(headers: &HeaderMap) -> Result<(), ApiError> {
	let host: &str = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or("");
	let allowed_host: bool = host.eq_ignore_ascii_case("127.0.0.1:17865") || host.eq_ignore_ascii_case("localhost:17865");
	if !allowed_host { return Err((StatusCode::FORBIDDEN, "请求的主机地址不受支持，请使用 127.0.0.1:17865 或 localhost:17865".into())); }

	// 非简单请求需通过浏览器的 CORS 预检；本服务不允许跨源预检。
	let token: bool = headers.get("x-l2d-workbench-request").or_else(|| headers.get("x-vts-request")).and_then(|value| value.to_str().ok()) == Some("1");
	let same_origin: bool = headers.get("sec-fetch-site").and_then(|value| value.to_str().ok()) == Some("same-origin");
	if token || same_origin { Ok(()) } else { Err((StatusCode::FORBIDDEN, "缺少同源请求标记，请刷新页面后重试".into())) }
}
pub(crate) async fn frame_socket(State(state): State<AppState>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Result<Response, ApiError> {
	let host: &str = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or("");
	if !host.eq_ignore_ascii_case("127.0.0.1:17865") && !host.eq_ignore_ascii_case("localhost:17865") { return Err((StatusCode::FORBIDDEN, "不支持的主机地址".into())); }
	if let Some(origin) = headers.get(header::ORIGIN).and_then(|value| value.to_str().ok()) {
		let local: bool = origin.eq_ignore_ascii_case("http://127.0.0.1:17865") || origin.eq_ignore_ascii_case("http://localhost:17865");
		let same_origin: bool = headers.get("sec-fetch-site").and_then(|value| value.to_str().ok()) == Some("same-origin");
		if !local && !same_origin { return Err((StatusCode::FORBIDDEN, "不支持的 WebSocket 来源".into())); }
	}
	Ok(upgrade.on_upgrade(move |socket: WebSocket| stream_frames(socket, state)))
}

async fn send_settings(socket: &mut WebSocket, state: &AppState) -> Result<(), ()> {
	let settings: Value = settings::snapshot(state).map_err(|_| ())?;
	let payload: String = serde_json::to_string(&json!({ "type": "settings", "settings": settings["settings"], "revision": settings["revision"] })).map_err(|_| ())?;
	socket.send(Message::Text(payload.into())).await.map_err(|_| ())
}

async fn stream_frames(mut socket: WebSocket, state: AppState) {
	let mut settings_changed: watch::Receiver<i64> = state.settings_changed.subscribe();
	if send_settings(&mut socket, &state).await.is_err() { return; }
	let mut interval: tokio::time::Interval = tokio::time::interval(Duration::from_millis(33));
	interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
	loop {
		tokio::select! {
			_ = interval.tick() => {
				let frame: FrameResponse = match tracking::frame_snapshot(&state) { Ok(frame) => frame, Err(_) => break };
				let payload: String = match serde_json::to_string(&frame) { Ok(payload) => payload, Err(_) => break };
				if socket.send(Message::Text(payload.into())).await.is_err() { break; }
			}
			changed = settings_changed.changed() => {
				if changed.is_err() || send_settings(&mut socket, &state).await.is_err() { break; }
			}
			message = socket.recv() => {
				match message { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => break, _ => {} }
			}
		}
	}
}
pub(crate) async fn index() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], FRONTEND) }


