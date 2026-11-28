use std::sync::MutexGuard;
use axum::{extract::State, http::{HeaderMap, StatusCode}, Json};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use crate::{authorize, ApiError, AppState};

pub(crate) fn snapshot(state: &AppState) -> Result<Value, ApiError> {
	let database: MutexGuard<'_, Connection> = state.database.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "数据库不可用".into()))?;
	let row: Option<(String, i64)> = database.query_row("SELECT value, revision FROM config WHERE key = 'settings'", [], |row| Ok((row.get(0)?, row.get(1)?))).optional().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	let (settings, revision): (Value, i64) = match row {
		Some((value, revision)) => (serde_json::from_str(&value).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("设置数据无效：{error}")))?, revision),
		None => (Value::Null, 0),
	};
	Ok(json!({ "settings": settings, "revision": revision }))
}

pub(crate) async fn get(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
	Ok(Json(snapshot(&state)?))
}
fn validate_mappings(value: &Value) -> Result<(), ApiError> {
	let mappings: &serde_json::Map<String, Value> = value.as_object().ok_or((StatusCode::BAD_REQUEST, "参数映射格式无效".into()))?;
	for mapping in mappings.values() {
		let mapping: &serde_json::Map<String, Value> = mapping.as_object().ok_or((StatusCode::BAD_REQUEST, "参数映射格式无效".into()))?;
		let min: Option<f64> = mapping.get("min").and_then(Value::as_f64);
		let max: Option<f64> = mapping.get("max").and_then(Value::as_f64);
		for key in ["min", "max"] {
			if let Some(value) = mapping.get(key) { if !value.is_null() && !value.is_number() { return Err((StatusCode::BAD_REQUEST, "参数上下限必须是数字或空值".into())); } }
		}
		if min.zip(max).map(|(min, max): (f64, f64)| min > max).unwrap_or(false) { return Err((StatusCode::BAD_REQUEST, "参数下限不能大于上限".into())); }
	}
	Ok(())
}
pub(crate) async fn put(State(state): State<AppState>, headers: HeaderMap, Json(settings): Json<Value>) -> Result<Json<Value>, ApiError> {
	authorize(&headers)?;
	let object: &serde_json::Map<String, Value> = settings.as_object().ok_or((StatusCode::BAD_REQUEST, "设置必须是 JSON 对象".into()))?;
	if let Some(mappings) = object.get("mappings") { validate_mappings(mappings)?; }
	if let Some(models) = object.get("modelMappings") {
		let models: &serde_json::Map<String, Value> = models.as_object().ok_or((StatusCode::BAD_REQUEST, "模型参数映射格式无效".into()))?;
		for mappings in models.values() { validate_mappings(mappings)?; }
	}
	let content: String = serde_json::to_string(&settings).map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
	if content.len() > 65536 { return Err((StatusCode::PAYLOAD_TOO_LARGE, "设置数据过大".into())); }
	let database: MutexGuard<'_, Connection> = state.database.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "数据库不可用".into()))?;
	database.execute("INSERT INTO config (key, value, revision) VALUES ('settings', ?1, 1) ON CONFLICT(key) DO UPDATE SET value = excluded.value, revision = config.revision + 1", params![content]).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	let revision: i64 = database.query_row("SELECT revision FROM config WHERE key = 'settings'", [], |row| row.get(0)).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	if let Ok(mut current) = state.hotkey_settings.lock() { *current = settings; }
	state.settings_changed.send_replace(revision);
	Ok(Json(json!({ "revision": revision })))
}
