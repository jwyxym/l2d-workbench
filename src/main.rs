use std::{
	env,
	fs,
	path::{Path, PathBuf},
	sync::{atomic::AtomicBool, mpsc::{self, Receiver, Sender}, Arc, Mutex, MutexGuard},
	thread,
	time::Instant,
};
use axum::{http::StatusCode, Router};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{json, Value};
use tokio::sync::{broadcast, watch, Notify};

mod hotkeys;
mod models;
mod settings;
mod state;
mod tracking;
mod server;

use state::*;
use server::authorize;

const FACE_MODEL: &[u8] = include_bytes!("../assets/face_landmarker.task");
#[cfg(not(debug_assertions))]
const FRONTEND: &str = include_str!("../dist/index.html");
type ApiError = (StatusCode, String);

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
	thread::spawn(move || tracking::tracking_worker(receiver, worker_tracking, worker_stopped));
	let (settings_changed, _): (watch::Sender<i64>, watch::Receiver<i64>) = watch::channel(0);
	let hotkey_settings: Arc<Mutex<Value>> = Arc::new(Mutex::new(settings.unwrap_or_else(|| json!({}))));
	let (hotkey_events, _): (broadcast::Sender<String>, broadcast::Receiver<String>) = broadcast::channel(128);
	let hotkey_capture: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));
	let state: AppState = AppState { models, tracking, tracking_stopped: stopped, tracking_jobs: sender, database, settings_changed, hotkey_settings, hotkey_events, hotkey_capture };
	hotkeys::start_listener(state.clone());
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
	let app: Router = server::router(state);
	println!("l2d-workbench\n设置页: http://127.0.0.1:17865/\n渲染页: http://127.0.0.1:17865/render.html");
	axum::serve(listener, app).await
}
