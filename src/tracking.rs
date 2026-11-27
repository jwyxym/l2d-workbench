use std::{error::Error, sync::{atomic::{AtomicBool, Ordering}, mpsc::Receiver, Arc, Mutex, MutexGuard}, time::{Duration, Instant}};
use axum::{extract::{Query, State}, http::{HeaderMap, StatusCode}, Json};
use image::RgbImage;
use mediapipe::{Category, FaceLandmarker, FaceLandmarkerResult, Image, ModelSource, NormalizedLandmark, Size, Timestamp};
use nokhwa::{pixel_format::RgbFormat, utils::{ApiBackend, CameraIndex, CameraInfo, RequestedFormat, RequestedFormatType}, query, Buffer, Camera};
use rusqlite::{params, Connection};
use tokio::sync::Notify;
use crate::{authorize, state::*, ApiError, FACE_MODEL};

type AppResult<T> = Result<T, Box<dyn Error>>;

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

pub(crate) fn tracking_worker(jobs: Receiver<TrackingJob>, shared: Arc<Mutex<Tracking>>, stopped: Arc<Notify>) {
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
pub(crate) async fn start(State(state): State<AppState>, headers: HeaderMap, Query(query): Query<CameraQuery>) -> Result<StatusCode, ApiError> {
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
pub(crate) async fn stop(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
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

pub(crate) async fn calibrate(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	let frame: Frame = tracking.frame.filter(|frame: &Frame| frame.at.elapsed() < Duration::from_secs(2)).ok_or((StatusCode::BAD_REQUEST, "没有可用的人脸数据".into()))?;
	let calibration: [f32; 3] = [frame.values.angle_x, frame.values.angle_y, frame.values.angle_z];
	save_calibration(&state.database, &calibration)?;
	tracking.calibration = calibration;
	Ok(StatusCode::OK)
}

pub(crate) async fn reset_calibration(State(state): State<AppState>, headers: HeaderMap) -> Result<StatusCode, ApiError> {
	authorize(&headers)?;
	let mut tracking: MutexGuard<'_, Tracking> = state.tracking.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "追踪状态不可用".into()))?;
	save_calibration(&state.database, &[0.0; 3])?;
	tracking.calibration = [0.0; 3];
	Ok(StatusCode::OK)
}

pub(crate) fn frame_snapshot(state: &AppState) -> Result<FrameResponse, ApiError> {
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

pub(crate) async fn frame(State(state): State<AppState>) -> Result<Json<FrameResponse>, ApiError> {
	Ok(Json(frame_snapshot(&state)?))
}

fn camera_id_for(info: &CameraInfo) -> String {
	let id: String = info.misc();
	if id.is_empty() { format!("name:{}", info.human_name()) } else { id }
}

pub(crate) async fn list_cameras() -> Result<Json<Vec<CameraDevice>>, ApiError> {
	let devices: Vec<CameraDevice> = tokio::task::spawn_blocking(|| -> Result<Vec<CameraDevice>, String> {
		let cameras: Vec<CameraInfo> = query(ApiBackend::Auto).map_err(|error| error.to_string())?;
		Ok(cameras.iter().map(|info: &CameraInfo| CameraDevice { id: camera_id_for(info), name: info.human_name() }).collect())
	}).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
	Ok(Json(devices))
}
