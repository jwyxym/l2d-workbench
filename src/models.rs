use std::{
	fs,
	path::{Component, Path, PathBuf},
};
use axum::{
	body::Body,
	extract::{Path as RoutePath, Query, State},
	http::{header, StatusCode},
	response::{IntoResponse, Response},
	Json,
};
use serde::Deserialize;
use crate::{ApiError, AppState};

fn collect_models(root: &Path, directory: &Path, models: &mut Vec<String>) -> std::io::Result<()> {
	for entry in fs::read_dir(directory)? {
		let entry: fs::DirEntry = entry?;
		let kind: fs::FileType = entry.file_type()?;
		let path: PathBuf = entry.path();
		if kind.is_dir() { collect_models(root, &path, models)?; }
		else if kind.is_file() && entry.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".model3.json") {
			if let Ok(relative) = path.strip_prefix(root) { if let Some(name) = relative.to_str() { models.push(name.replace('\\', "/")); } }
		}
	}
	Ok(())
}

pub(crate) async fn list_models(State(state): State<AppState>) -> Result<Json<Vec<String>>, ApiError> {
	let mut paths: Vec<String> = Vec::new();
	collect_models(&state.models, &state.models, &mut paths).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	paths.sort();
	Ok(Json(paths))
}

#[derive(Deserialize)]
pub(crate) struct ModelResourcesQuery { model: String }

fn collect_model_resources(root: &Path, directory: &Path, resources: &mut Vec<String>) -> std::io::Result<()> {
	for entry in fs::read_dir(directory)? {
		let entry: fs::DirEntry = entry?;
		let kind: fs::FileType = entry.file_type()?;
		let path: PathBuf = entry.path();
		if kind.is_dir() { collect_model_resources(root, &path, resources)?; }
		else if kind.is_file() {
			let name: String = entry.file_name().to_string_lossy().to_ascii_lowercase();
			if name.ends_with(".motion3.json") || name.ends_with(".exp3.json") {
				if let Ok(relative) = path.strip_prefix(root) { if let Some(value) = relative.to_str() { resources.push(value.replace('\\', "/")); } }
			}
		}
	}
	Ok(())
}

pub(crate) async fn model_resources(State(state): State<AppState>, Query(query): Query<ModelResourcesQuery>) -> Result<Json<Vec<String>>, ApiError> {
	let path: &Path = Path::new(&query.model);
	if path.components().any(|part: Component<'_>| !matches!(part, Component::Normal(_))) || !query.model.to_ascii_lowercase().ends_with(".model3.json") { return Err((StatusCode::BAD_REQUEST, "模型路径无效".into())); }
	let resolved: PathBuf = state.models.join(path).canonicalize().map_err(|_| (StatusCode::NOT_FOUND, "模型不存在".into()))?;
	if !resolved.starts_with(&state.models) || !resolved.is_file() { return Err((StatusCode::NOT_FOUND, "模型不存在".into())); }
	let directory: &Path = resolved.parent().ok_or((StatusCode::BAD_REQUEST, "模型路径无效".into()))?;
	let mut resources: Vec<String> = Vec::new();
	collect_model_resources(directory, directory, &mut resources).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	resources.sort();
	Ok(Json(resources))
}

async fn file(root: &Path, relative: &str) -> Response {
	let path: &Path = Path::new(relative);
	if path.components().any(|part: Component<'_>| !matches!(part, Component::Normal(_))) { return StatusCode::FORBIDDEN.into_response(); }
	let resolved: PathBuf = match root.join(path).canonicalize() { Ok(path) if path.starts_with(root) => path, _ => return StatusCode::NOT_FOUND.into_response() };
	let data: Vec<u8> = match tokio::fs::read(&resolved).await { Ok(data) => data, Err(_) => return StatusCode::NOT_FOUND.into_response() };
	let mime: &str = match resolved.extension().and_then(|ext| ext.to_str()).unwrap_or("") { "html" => "text/html; charset=utf-8", "js" => "text/javascript; charset=utf-8", "css" => "text/css; charset=utf-8", "json" => "application/json", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "wasm" => "application/wasm", _ => "application/octet-stream" };
	([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], Body::from(data)).into_response()
}

pub(crate) async fn model_file(State(state): State<AppState>, RoutePath(path): RoutePath<String>) -> Response { file(&state.models, &path).await }
