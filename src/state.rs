use std::{path::PathBuf, sync::{atomic::AtomicBool, mpsc::Sender, Arc, Mutex}, time::Instant};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{broadcast, watch, Notify};

#[derive(Clone)]
pub(crate) struct AppState {
	pub(crate) models: PathBuf,
	pub(crate) tracking: Arc<Mutex<Tracking>>,
	pub(crate) tracking_stopped: Arc<Notify>,
	pub(crate) tracking_jobs: Sender<TrackingJob>,
	pub(crate) database: Arc<Mutex<Connection>>,
	pub(crate) settings_changed: watch::Sender<i64>,
	pub(crate) hotkey_settings: Arc<Mutex<Value>>,
	pub(crate) hotkey_events: broadcast::Sender<String>,
	pub(crate) hotkey_capture: Arc<Mutex<Option<Instant>>>,
}

pub(crate) struct TrackingJob {
	pub(crate) camera: String,
	pub(crate) cancel: Arc<AtomicBool>,
}

pub(crate) struct Tracking {
	pub(crate) active: bool,
	pub(crate) cancel: Option<Arc<AtomicBool>>,
	pub(crate) frame: Option<Frame>,
	pub(crate) phase: &'static str,
	pub(crate) phase_at: Instant,
	pub(crate) last_capture: Option<Instant>,
	pub(crate) calibration: [f32; 3],
	pub(crate) error: Option<String>,
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
	pub(crate) values: Values,
	pub(crate) at: Instant,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Values {
	pub(crate) angle_x: f32,
	pub(crate) angle_y: f32,
	pub(crate) angle_z: f32,
	pub(crate) eye_left: f32,
	pub(crate) eye_right: f32,
	pub(crate) mouth_open: f32,
	pub(crate) mouth_smile: f32,
	pub(crate) brow_left: f32,
	pub(crate) brow_right: f32,
}

#[derive(Serialize)]
pub(crate) struct FrameResponse {
	pub(crate) running: bool,
	pub(crate) stopping: bool,
	pub(crate) phase: &'static str,
	pub(crate) phase_age_ms: u64,
	pub(crate) last_capture_age_ms: Option<u64>,
	pub(crate) found: bool,
	pub(crate) values: Option<Values>,
	pub(crate) error: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct CameraQuery { pub(crate) camera: String }

#[derive(Serialize)]
pub(crate) struct CameraDevice { pub(crate) id: String, pub(crate) name: String }

