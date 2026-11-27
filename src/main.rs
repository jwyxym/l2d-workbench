use std::{
	env,
	error::Error,
	fs,
	path::{Component, Path, PathBuf},
	sync::{atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, Sender}, Arc, Mutex, MutexGuard},
	thread,
	time::{Duration, Instant},
};
use axum::{
	body::Body,
	extract::{ws::{Message, WebSocket, WebSocketUpgrade}, Path as RoutePath, Query, State},
	http::{header, HeaderMap, StatusCode},
	response::{IntoResponse, Response},
	routing::{get, post},
	Json, Router,
};
use image::RgbImage;
use mediapipe::{Category, FaceLandmarker, FaceLandmarkerResult, Image, ModelSource, NormalizedLandmark, Size, Timestamp};
use nokhwa::{
	pixel_format::RgbFormat,
	utils::{ApiBackend, CameraIndex, CameraInfo, RequestedFormat, RequestedFormatType},
	query, Buffer, Camera,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{watch, Notify};

const FACE_MODEL: &[u8] = include_bytes!("../assets/face_landmarker.task");
const FRONTEND: &str = include_str!("../dist/index.html");
type AppResult<T> = Result<T, Box<dyn Error>>;
type ApiError = (StatusCode, String);

#[derive(Clone)]
struct AppState {
	models: PathBuf,
	tracking: Arc<Mutex<Tracking>>,
	tracking_stopped: Arc<Notify>,
	tracking_jobs: Sender<TrackingJob>,
	database: Arc<Mutex<Connection>>,
	settings_changed: watch::Sender<i64>,
}

struct TrackingJob {
	camera: String,
	cancel: Arc<AtomicBool>,
}

struct Tracking {
	active: bool,
	cancel: Option<Arc<AtomicBool>>,
	frame: Option<Frame>,
	phase: &'static str,
	phase_at: Instant,
	last_capture: Option<Instant>,
	calibration: [f32; 3],
	error: Option<String>,
}

#[derive(Clone, Copy)]
struct Frame {
	values: Values,
	at: Instant,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
struct Values {
	angle_x: f32,
	angle_y: f32,
	angle_z: f32,
	eye_left: f32,
	eye_right: f32,
	mouth_open: f32,
	mouth_smile: f32,
	brow_left: f32,
	brow_right: f32,
}

#[derive(Serialize)]
struct FrameResponse {
	running: bool,
	stopping: bool,
	phase: &'static str,
	phase_age_ms: u64,
	last_capture_age_ms: Option<u64>,
	found: bool,
	values: Option<Values>,
	error: Option<String>,
}

#[derive(Deserialize)]
struct CameraQuery { camera: String }

#[derive(Serialize)]
struct CameraDevice { id: String, name: String }

fn shape(shapes: &[Category], name: &str) -> f32 {
	shapes.iter().find(|item: &&Category| item.category_name.as_deref() == Some(name)).map(|item: &Category| item.score.get()).unwrap_or(0.0)
}

fn convert(result: &FaceLandmarkerResult) -> Option<Values> {
	let points: &Vec<NormalizedLandmark> = result.landmarks.first()?;
	let shapes: &Vec<Category> = result.blendshapes.first()?;
	if points.len() <= 263 { return None; }
	let left_x: f32 = points[33].point.x();
	let right_x: f32 = points[263].point.x();
	let left_y: f32 = points[33].point.y();
	let right_y: f32 = points[263].point.y();
	let width: f32 = (right_x - left_x).abs().max(0.01);
	Some(Values {
		angle_x: ((points[1].point.x() - (left_x + right_x) * 0.5) / width * 120.0).clamp(-30.0, 30.0),
		angle_y: (((points[1].point.y() - (left_y + right_y) * 0.5) / width - 0.36) * -100.0).clamp(-30.0, 30.0),
		angle_z: ((right_y - left_y).atan2(right_x - left_x).to_degrees() * -1.0).clamp(-30.0, 30.0),
		eye_left: 1.0 - shape(shapes, "eyeBlinkLeft"),
		eye_right: 1.0 - shape(shapes, "eyeBlinkRight"),
		mouth_open: shape(shapes, "jawOpen"),
		mouth_smile: (shape(shapes, "mouthSmileLeft") + shape(shapes, "mouthSmileRight")) * 0.5,
		brow_left: shape(shapes, "browOuterUpLeft") - shape(shapes, "browDownLeft"),
		brow_right: shape(shapes, "browOuterUpRight") - shape(shapes, "browDownRight"),
	})
}

fn set_phase(shared: &Arc<Mutex<Tracking>>, phase: &'static str) -> AppResult<()> {
	let mut tracking: MutexGuard<'_, Tracking> = shared.lock().map_err(|_| "追踪状态不可用")?;
	tracking.phase = phase;
	tracking.phase_at = Instant::now();
	Ok(())
}
fn track(camera_id: &str, shared: &Arc<Mutex<Tracking>>, cancel: &AtomicBool, detector: &mut FaceLandmarker, started: Instant, last_ms: &mut i64) -> AppResult<()> {
	if cancel.load(Ordering::Relaxed) { return Ok(()); }
	set_phase(shared, "opening_camera")?;
	let requested: RequestedFormat<'_> = RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
	let cameras: Vec<CameraInfo> = query(ApiBackend::Auto)?;
	let mut matches: Vec<CameraInfo> = cameras.into_iter().filter(|info: &CameraInfo| camera_id_for(info) == camera_id).collect();
	if matches.len() != 1 { return Err(if matches.is_empty() { "未找到所选摄像头，请重新选择" } else { "摄像头标识重复，无法确定设备" }.into()); }
	let device: CameraInfo = matches.remove(0);
	let index: CameraIndex = if cfg!(target_os = "windows") && !device.misc().is_empty() { CameraIndex::String(device.misc()) } else { device.index().clone() };
	let mut camera: Camera = Camera::new(index, requested)?;
	camera.open_stream()?;
	while !cancel.load(Ordering::Relaxed) {
		set_phase(shared, "waiting_frame")?;
		let frame: Buffer = camera.frame().map_err(|error| format!("读取摄像头画面失败：{error}"))?;
		{ let mut tracking: MutexGuard<'_, Tracking> = shared.lock().map_err(|_| "追踪状态不可用")?; tracking.last_capture = Some(Instant::now()); tracking.phase = "processing"; tracking.phase_at = Instant::now(); }
		if cancel.load(Ordering::Relaxed) { break; }
		let rgb: RgbImage = frame.decode_image::<RgbFormat>()?;
		let size: Size = Size { width: rgb.width(), height: rgb.height() };
		let image: Image = Image::from_rgb(size, rgb.as_raw())?;
		let timestamp: i64 = (started.elapsed().as_millis() as i64).max(*last_ms + 1);
		*last_ms = timestamp;
		let result: FaceLandmarkerResult = detector.detect_for_video(&image, Timestamp::from_millis(timestamp)).map_err(|error| format!("面部识别失败：{error}"))?;
		let mut state: MutexGuard<'_, Tracking> = shared.lock().map_err(|_| "追踪状态不可用")?;
		state.frame = convert(&result).map(|values: Values| Frame { values, at: Instant::now() });
	}
	camera.stop_stream()?;
	Ok(())
}

fn tracking_worker(jobs: Receiver<TrackingJob>, shared: Arc<Mutex<Tracking>>, stopped: Arc<Notify>) {
	let mut detector: Option<FaceLandmarker> = None;
	let started: Instant = Instant::now();
	let mut last_ms: i64 = -1;
	while let Ok(job) = jobs.recv() {
		let outcome: AppResult<()> = (|| -> AppResult<()> {
			if job.cancel.load(Ordering::Relaxed) { return Ok(()); }
			if detector.is_none() {
				set_phase(&shared, "initializing_detector")?;
				detector = Some(FaceLandmarker::builder(ModelSource::bytes(FACE_MODEL.to_vec())).output_blendshapes(true).build_for_video()?);
			}
			if job.cancel.load(Ordering::Relaxed) { return Ok(()); }
			let detector: &mut FaceLandmarker = detector.as_mut().ok_or("识别器初始化失败")?;
			track(&job.camera, &shared, &job.cancel, detector, started, &mut last_ms)
		})();
		if let Ok(mut tracking) = shared.lock() {
			tracking.active = false;
			tracking.phase = "idle";
			tracking.phase_at = Instant::now();
			tracking.frame = None;
			tracking.cancel = None;
			if !job.cancel.load(Ordering::Relaxed) { if let Err(error) = outcome { eprintln!("摄像头追踪失败：{error}"); tracking.error = Some(error.to_string()); } }
		}
		stopped.notify_one();
	}
}
fn authorize(headers: &HeaderMap) -> Result<(), ApiError> {
	let host: &str = headers.get(header::HOST).and_then(|value| value.to_str().ok()).unwrap_or("");
	let allowed_host: bool = host.eq_ignore_ascii_case("127.0.0.1:17865") || host.eq_ignore_ascii_case("localhost:17865");
	if !allowed_host { return Err((StatusCode::FORBIDDEN, "请求的主机地址不受支持，请使用 127.0.0.1:17865 或 localhost:17865".into())); }

	// 非简单请求需通过浏览器的 CORS 预检；本服务不允许跨源预检。
	let token: bool = headers.get("x-l2d-workbench-request").or_else(|| headers.get("x-vts-request")).and_then(|value| value.to_str().ok()) == Some("1");
	let same_origin: bool = headers.get("sec-fetch-site").and_then(|value| value.to_str().ok()) == Some("same-origin");
	if token || same_origin { Ok(()) } else { Err((StatusCode::FORBIDDEN, "缺少同源请求标记，请刷新页面后重试".into())) }
}
async fn start(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<CameraQuery>) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	if query.camera.is_empty() || query.camera.len() > 4096 { return Err((StatusCode::BAD_REQUEST, "请选择有效的摄像头".into())); }
	let deadline: tokio::time::Instant = tokio::time::Instant::now() + Duration::from_secs(30);
	loop {
		{
			let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
			if !tracking.active {
				let cancel: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
				tracking.active = true;
				tracking.phase = "starting";
				tracking.phase_at = Instant::now();
				tracking.last_capture = None;
				tracking.frame = None;
				tracking.error = None;
				tracking.cancel = Some(Arc::clone(&cancel));
				if state.tracking_jobs.send(TrackingJob { camera: query.camera.clone(), cancel }).is_err() {
					tracking.active = false;
					tracking.cancel = None;
					return Err((StatusCode::INTERNAL_SERVER_ERROR, "追踪工作线程已退出".into()));
				}
				return Ok(StatusCode::OK);
			}
			let stopping: bool = tracking.cancel.as_ref().map(|cancel: &Arc<AtomicBool>| cancel.load(Ordering::Relaxed)).unwrap_or(false);
			if !stopping { return Err((StatusCode::CONFLICT, "摄像头已启动".into())); }
		}
		if tokio::time::timeout_at(deadline, state.tracking_stopped.notified()).await.is_err() {
			return Err((StatusCode::SERVICE_UNAVAILABLE, "摄像头仍在释放，请检查设备或重启程序".into()));
		}
	}
}
async fn stop(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	if let Some(cancel) = &tracking.cancel { cancel.store(true, Ordering::Relaxed); }
	tracking.frame = None;
	Ok(StatusCode::OK)
}

fn save_calibration(database: &Arc<Mutex<Connection>>, calibration: &[f32; 3]) -> Result<(), ApiError> {
	let json: String = serde_json::to_string(calibration).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	let database: MutexGuard<'_, Connection> = database.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "数据库不可用".into()))?;
	database.execute("INSERT INTO config (key, value, revision) VALUES ('calibration', ?1, 1) ON CONFLICT(key) DO UPDATE SET value = excluded.value, revision = config.revision + 1", params![json]).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	Ok(())
}

fn settings_snapshot(state: &AppState) -> Result<Value, ApiError> {
	let database: MutexGuard<'_, Connection> = state.database.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "数据库不可用".into()))?;
	let row: Option<(String, i64)> = database.query_row("SELECT value, revision FROM config WHERE key = 'settings'", [], |row| Ok((row.get(0)?, row.get(1)?))).optional().map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	let (settings, revision): (Value, i64) = match row {
		Some((value, revision)) => (serde_json::from_str(&value).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("设置数据无效：{error}")))?, revision),
		None => (Value::Null, 0),
	};
	Ok(json!({ "settings": settings, "revision": revision }))
}

async fn get_settings(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
	Ok(Json(settings_snapshot(&state)?))
}
async fn put_settings(State(state): State<AppState>, headers: HeaderMap, Json(settings): Json<Value>) -> Result<Json<Value>, ApiError> {
	authorize(&headers)?;
	let object: &serde_json::Map<String, Value> = settings.as_object().ok_or((StatusCode::BAD_REQUEST, "设置必须是 JSON 对象".into()))?;
	if let Some(mappings) = object.get("mappings") {
		let mappings: &serde_json::Map<String, Value> = mappings.as_object().ok_or((StatusCode::BAD_REQUEST, "参数映射格式无效".into()))?;
		for mapping in mappings.values() {
			let mapping: &serde_json::Map<String, Value> = mapping.as_object().ok_or((StatusCode::BAD_REQUEST, "参数映射格式无效".into()))?;
			let min: Option<f64> = mapping.get("min").and_then(Value::as_f64);
			let max: Option<f64> = mapping.get("max").and_then(Value::as_f64);
			for key in ["min", "max"] {
				if let Some(value) = mapping.get(key) { if !value.is_null() && !value.is_number() { return Err((StatusCode::BAD_REQUEST, "参数上下限必须是数字或空值".into())); } }
			}
			if min.zip(max).map(|(min, max): (f64, f64)| min > max).unwrap_or(false) { return Err((StatusCode::BAD_REQUEST, "参数下限不能大于上限".into())); }
		}
	}
	let content: String = serde_json::to_string(&settings).map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
	if content.len() > 65536 { return Err((StatusCode::PAYLOAD_TOO_LARGE, "设置数据过大".into())); }
	let database: MutexGuard<'_, Connection> = state.database.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "数据库不可用".into()))?;
	database.execute("INSERT INTO config (key, value, revision) VALUES ('settings', ?1, 1) ON CONFLICT(key) DO UPDATE SET value = excluded.value, revision = config.revision + 1", params![content]).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	let revision: i64 = database.query_row("SELECT revision FROM config WHERE key = 'settings'", [], |row| row.get(0)).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	state.settings_changed.send_replace(revision);
	Ok(Json(json!({ "revision": revision })))
}
async fn calibrate(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	let frame: Frame = tracking.frame.filter(|frame: &Frame| frame.at.elapsed() < Duration::from_secs(2)).ok_or((StatusCode::BAD_REQUEST, "没有可用的人脸数据".into()))?;
	let calibration: [f32; 3] = [frame.values.angle_x, frame.values.angle_y, frame.values.angle_z];
	save_calibration(&state.database, &calibration)?;
	tracking.calibration = calibration;
	Ok(StatusCode::OK)
}

async fn reset_calibration(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	save_calibration(&state.database, &[0.0; 3])?;
	tracking.calibration = [0.0; 3];
	Ok(StatusCode::OK)
}

fn frame_snapshot(state: &AppState) -> Result<FrameResponse, ApiError> {
	let tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	let stopping: bool = tracking.cancel.as_ref().map(|cancel: &Arc<AtomicBool>| cancel.load(Ordering::Relaxed)).unwrap_or(false);
	let frame: Option<Frame> = tracking.frame.filter(|frame: &Frame| tracking.active && !stopping && frame.at.elapsed() < Duration::from_secs(2));
	let values: Option<Values> = frame.map(|frame: Frame| {
		let mut values: Values = frame.values;
		values.angle_x -= tracking.calibration[0];
		values.angle_y -= tracking.calibration[1];
		values.angle_z -= tracking.calibration[2];
		values
	});
	Ok(FrameResponse { running: tracking.active, stopping, phase: tracking.phase, phase_age_ms: tracking.phase_at.elapsed().as_millis().min(u64::MAX as u128) as u64, last_capture_age_ms: tracking.last_capture.map(|at: Instant| at.elapsed().as_millis().min(u64::MAX as u128) as u64), found: values.is_some(), values, error: tracking.error.clone() })
}

async fn frame(State(state): State<AppState>) -> Result<Json<FrameResponse>, ApiError> {
	Ok(Json(frame_snapshot(&state)?))
}

async fn frame_socket(State(state): State<AppState>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Result<Response, ApiError> {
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
	let settings: Value = settings_snapshot(state).map_err(|_| ())?;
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
				let frame: FrameResponse = match frame_snapshot(&state) { Ok(frame) => frame, Err(_) => break };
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

fn camera_id_for(info: &CameraInfo) -> String {
	let id: String = info.misc();
	if id.is_empty() { format!("name:{}", info.human_name()) } else { id }
}

async fn list_cameras() -> Result<Json<Vec<CameraDevice>>, ApiError> {
	let devices: Vec<CameraDevice> = tokio::task::spawn_blocking(|| -> Result<Vec<CameraDevice>, String> {
		let cameras: Vec<CameraInfo> = query(ApiBackend::Auto).map_err(|error| error.to_string())?;
		Ok(cameras.iter().map(|info: &CameraInfo| CameraDevice { id: camera_id_for(info), name: info.human_name() }).collect())
	}).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	Ok(Json(devices))
}
async fn list_models(State(state): State<AppState>) -> Result<Json<Vec<String>>, ApiError> {
	let mut paths: Vec<String> = Vec::new();
	collect_models(&state.models, &state.models, &mut paths).map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	paths.sort();
	Ok(Json(paths))
}

async fn file(root: &Path, relative: &str) -> Response {
	let path: &Path = Path::new(relative);
	if path.components().any(|part: Component<'_>| !matches!(part, Component::Normal(_))) { return StatusCode::FORBIDDEN.into_response(); }
	let resolved: PathBuf = match root.join(path).canonicalize() { Ok(path) if path.starts_with(root) => path, _ => return StatusCode::NOT_FOUND.into_response() };
	let data: Vec<u8> = match tokio::fs::read(&resolved).await { Ok(data) => data, Err(_) => return StatusCode::NOT_FOUND.into_response() };
	let mime: &str = match resolved.extension().and_then(|ext| ext.to_str()).unwrap_or("") { "html" => "text/html; charset=utf-8", "js" => "text/javascript; charset=utf-8", "css" => "text/css; charset=utf-8", "json" => "application/json", "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "wasm" => "application/wasm", _ => "application/octet-stream" };
	([(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, "no-store"), (header::X_CONTENT_TYPE_OPTIONS, "nosniff")], Body::from(data)).into_response()
}

async fn index() -> impl IntoResponse { ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store")], FRONTEND) }
async fn model_file(State(state): State<AppState>, RoutePath(path): RoutePath<String>) -> Response { file(&state.models, &path).await }

#[tokio::main]
async fn main() -> std::io::Result<()> {
	let args: Vec<String> = env::args().collect();
	let executable: PathBuf = env::current_exe()?;
	let executable_dir: &Path = executable.parent().ok_or_else(|| std::io::Error::other("无法确定程序目录"))?;
	let base: PathBuf = if cfg!(debug_assertions) { env::current_dir()? } else { executable_dir.to_path_buf() };
	let model_path: PathBuf = args.get(1).map(PathBuf::from).unwrap_or_else(|| base.join("models"));
	fs::create_dir_all(&model_path)?;
	let models: PathBuf = model_path.canonicalize()?;
	let database: Connection = Connection::open(base.join("config.db")).map_err(std::io::Error::other)?;
	database.execute_batch("CREATE TABLE IF NOT EXISTS config (key TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL, revision INTEGER NOT NULL DEFAULT 1)").map_err(std::io::Error::other)?;
	let calibration_json: Option<String> = database.query_row("SELECT value FROM config WHERE key = 'calibration'", [], |row| row.get(0)).optional().map_err(std::io::Error::other)?;
	let calibration: [f32; 3] = calibration_json.as_deref().and_then(|value: &str| serde_json::from_str(value).ok()).unwrap_or([0.0; 3]);
	let settings_json: Option<String> = database.query_row("SELECT value FROM config WHERE key = 'settings'", [], |row| row.get(0)).optional().map_err(std::io::Error::other)?;
	let settings: Option<Value> = settings_json.as_deref().and_then(|value: &str| serde_json::from_str(value).ok());
	let auto_start: bool = settings.as_ref().and_then(|value: &Value| value.get("autoStartCamera")).and_then(Value::as_bool).unwrap_or(false);
	let camera_id: String = settings.as_ref().and_then(|value: &Value| value.get("cameraDevice")).and_then(Value::as_str).unwrap_or("").to_string();
	let database: Arc<Mutex<Connection>> = Arc::new(Mutex::new(database));
	let tracking: Arc<Mutex<Tracking>> = Arc::new(Mutex::new(Tracking { active: false, cancel: None, frame: None, phase: "idle", phase_at: Instant::now(), last_capture: None, calibration, error: None }));
	let stopped: Arc<Notify> = Arc::new(Notify::new());
	let (sender, receiver): (Sender<TrackingJob>, Receiver<TrackingJob>) = mpsc::channel();
	let worker_tracking: Arc<Mutex<Tracking>> = Arc::clone(&tracking);
	let worker_stopped: Arc<Notify> = Arc::clone(&stopped);
	thread::spawn(move || tracking_worker(receiver, worker_tracking, worker_stopped));
	let (settings_changed, _): (watch::Sender<i64>, watch::Receiver<i64>) = watch::channel(0);
	let state: AppState = AppState { models, tracking, tracking_stopped: stopped, tracking_jobs: sender, database, settings_changed };
	let listener: tokio::net::TcpListener = tokio::net::TcpListener::bind("127.0.0.1:17865").await?;
	if auto_start && !camera_id.is_empty() {
		let cancel: Arc<AtomicBool> = Arc::new(AtomicBool::new(false));
		let mut current: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| std::io::Error::other("追踪状态不可用"))?;
		current.active = true;
		current.phase = "starting";
		current.phase_at = Instant::now();
		current.cancel = Some(Arc::clone(&cancel));
		state.tracking_jobs.send(TrackingJob { camera: camera_id, cancel }).map_err(std::io::Error::other)?;
	}
	let app: Router = Router::new().route("/", get(index)).route("/index.html", get(index)).route("/render.html", get(index)).route("/api/settings", get(get_settings).put(put_settings)).route("/api/cameras", get(list_cameras)).route("/api/models", get(list_models)).route("/api/frame", get(frame)).route("/api/frame/ws", get(frame_socket)).route("/api/start", post(start)).route("/api/stop", post(stop)).route("/api/calibrate", post(calibrate)).route("/api/reset-calibration", post(reset_calibration)).route("/models/{*path}", get(model_file)).with_state(state);
	println!("l2d-workbench\n设置页: http://127.0.0.1:17865/\n渲染页: http://127.0.0.1:17865/render.html");
	axum::serve(listener, app).await
}
