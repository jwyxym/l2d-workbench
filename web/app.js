const isRenderPage = location.pathname.endsWith("render.html");
if (isRenderPage) {
	document.documentElement.classList.add("render-page");
	document.body.className = "render";
	document.title = "l2d-workbench 渲染";
	const stage = document.createElement("div");
	stage.id = "stage";
	const status = document.createElement("div");
	status.id = "renderStatus";
	status.textContent = "请在地址中指定 model 参数";
	document.body.replaceChildren(stage, status);
}

const defaults = {
	model: "", cameraDevice: "", trackingTransport: "poll", autoStartCamera: false, autoBlink: false, blinkInterval: 4, blinkDuration: 0.2, smoothing: 0.6, mirror: true, scale: 1, x: 0, y: 0, background: "#202330", transparent: true, hotkeys: {}, modelMappings: {},
	mappings: {
		angleX: { label: "头部左右", id: "ParamAngleX", gain: 1, offset: 0 },
		angleY: { label: "头部上下", id: "ParamAngleY", gain: 1, offset: 0 },
		angleZ: { label: "头部倾斜", id: "ParamAngleZ", gain: 1, offset: 0 },
		bodyX: { label: "身体左右", id: "ParamBodyAngleX", gain: 1 / 3, offset: 0, min: -10, max: 10 },
		bodyY: { label: "身体上下", id: "ParamBodyAngleY", gain: 1 / 3, offset: 0, min: -10, max: 10 },
		bodyZ: { label: "身体倾斜", id: "ParamBodyAngleZ", gain: 1 / 3, offset: 0, min: -10, max: 10 },
		eyeLeft: { label: "左眼开合", id: "ParamEyeLOpen", gain: 1, offset: 0 },
		eyeRight: { label: "右眼开合", id: "ParamEyeROpen", gain: 1, offset: 0 },
		mouthOpen: { label: "嘴部开合", id: "ParamMouthOpenY", gain: 1, offset: 0 },
		mouthSmile: { label: "嘴部微笑", id: "ParamMouthForm", gain: 1, offset: 0 },
		browLeft: { label: "左眉", id: "ParamBrowLY", gain: 1, offset: 0 },
		browRight: { label: "右眉", id: "ParamBrowRY", gain: 1, offset: 0 }
	}
};
const key = "l2d-workbench-settings-v2";
const legacyKey = "vts-rust-settings-v2";
const isRender = isRenderPage;
const renderModel = isRender ? new URLSearchParams(location.search).get("model") || "" : "";
const element = (id) => document.getElementById(id);
const readSettings = () => {
	try { return JSON.parse(localStorage.getItem(key) || localStorage.getItem(legacyKey) || "{}"); }
	catch { return {}; }
};
const normalizeMappings = (saved) => {
	const mappings = {};
	for (const [name, mapping] of Object.entries(defaults.mappings)) mappings[name] = { ...mapping, ...(saved?.[name] || {}), min: saved?.[name] && Object.hasOwn(saved[name], "min") ? saved[name].min : mapping.min ?? null, max: saved?.[name] && Object.hasOwn(saved[name], "max") ? saved[name].max : mapping.max ?? null };
	return mappings;
};
const migrateMappings = (target) => {
	if (!target.model || !target.mappings || typeof target.mappings !== "object" || Array.isArray(target.mappings)) return false;
	if (!Object.hasOwn(target.modelMappings, target.model)) target.modelMappings[target.model] = normalizeMappings(target.mappings);
	delete target.mappings;
	return true;
};
const mergeSettings = (saved) => {
	const merged = { ...structuredClone(defaults), ...(saved || {}) };
	if (!merged.hotkeys || typeof merged.hotkeys !== "object" || Array.isArray(merged.hotkeys)) merged.hotkeys = {};
	if (!merged.modelMappings || typeof merged.modelMappings !== "object" || Array.isArray(merged.modelMappings)) merged.modelMappings = {};
	for (const [path, mappings] of Object.entries(merged.modelMappings)) merged.modelMappings[path] = normalizeMappings(mappings);
	if (!Object.hasOwn(saved || {}, "mappings")) delete merged.mappings;
	migrateMappings(merged);
	return merged;
};
let settings = mergeSettings(readSettings());
if (isRender) settings.model = renderModel;
const defaultMappings = normalizeMappings();
const currentMappings = () => settings.modelMappings[settings.model] || defaultMappings;
let revision = 0;
let dirty = false;
let saving = false;
let saveTimer = null;
let pendingSettings = null;
let refreshForm = () => {};
let refreshHotkeys = () => {};

let values = {};
let faceFound = false;
let model = null;
let loadedModelPath = "";
let app = null;
let loading = 0;
let activeExpression = null;
const channel = new BroadcastChannel("l2d-workbench-v2");
const status = (message) => { const target = element(isRender ? "renderStatus" : "status"); if (target) target.textContent = message; };
let hotkeyQueue = Promise.resolve();
const runHotkey = (action, report = true) => {
	const target = model;
	const targetPath = settings.model;
	if (!target || loadedModelPath !== targetPath || !action) return;
	hotkeyQueue = hotkeyQueue.then(async () => {
		if (target !== model || targetPath !== settings.model || loadedModelPath !== targetPath) return;
		try {
			let success = true;
			if (action.type === "motion") {
				target.internalModel.motionManager.stopAllMotions();
				success = await target.motion(action.group, action.index, 3);
			}
			else if (action.type === "expression") {
				const manager = target.internalModel.motionManager.expressionManager;
				if (!manager) throw new Error("模型没有可用表情");
				if (activeExpression === action.name) { manager.resetExpression(); manager.currentExpression = manager.defaultExpression; activeExpression = null; }
				else { success = await target.expression(action.name); if (success && target === model) activeExpression = action.name; }
			} else if (action.type === "resetExpression") {
				const manager = target.internalModel.motionManager.expressionManager;
				if (manager) { manager.resetExpression(); manager.currentExpression = manager.defaultExpression; }
				activeExpression = null;
			} else return;
			if (!success) throw new Error("动作或表情无法播放，请检查模型文件");
		} catch (error) { if (report) status(`热键执行失败：${error.message}`); }
	});
};
const hotkeyRequest = async (path, data) => {
	const response = await fetch(path, { method: "POST", headers: { "Content-Type": "application/json", "X-L2D-Workbench-Request": "1" }, body: JSON.stringify(data) });
	if (!response.ok) throw new Error(await response.text());
};
const triggerHotkey = (action) => hotkeyRequest("/api/hotkeys/trigger", { model: settings.model, action }).catch((error) => status(`热键执行失败：${error.message}`));
let captureRequest = Promise.resolve();
const setHotkeyCapture = (active) => {
	captureRequest = captureRequest.catch(() => {}).then(() => hotkeyRequest("/api/hotkeys/capture", { active })).catch((error) => status(`热键录入失败：${error.message}`));
};
const supportedHotkeyCode = (code) => /^(Key[A-Z]|Digit[0-9]|Numpad[0-9]|F([1-9]|1[0-9]|2[0-4]))$/.test(code) || ["ControlLeft", "ControlRight", "ShiftLeft", "ShiftRight", "AltLeft", "AltRight", "MetaLeft", "MetaRight", "Space", "Enter", "Tab", "Escape", "Backspace", "Delete", "Insert", "Home", "End", "PageUp", "PageDown", "ArrowLeft", "ArrowUp", "ArrowRight", "ArrowDown", "Minus", "Equal", "BracketLeft", "BracketRight", "Backslash", "Semicolon", "Quote", "Backquote", "Comma", "Period", "Slash", "NumpadAdd", "NumpadSubtract", "NumpadMultiply", "NumpadDivide", "NumpadDecimal"].includes(code);
let hotkeySocket = null;
let hotkeyReconnect = null;
let hotkeyStopped = false;
const connectHotkeys = () => {
	if (hotkeyStopped) return;
	const protocol = location.protocol === "https:" ? "wss:" : "ws:";
	const socket = new WebSocket(`${protocol}//${location.host}/api/hotkeys/ws`);
	hotkeySocket = socket;
	socket.onmessage = (event) => {
		try { const message = JSON.parse(event.data); if (message.type === "hotkey" && message.model === settings.model) runHotkey(message.action); }
		catch { status("热键消息格式错误"); }
	};
	socket.onclose = () => { if (hotkeySocket === socket) hotkeySocket = null; if (!hotkeyStopped) hotkeyReconnect = setTimeout(connectHotkeys, 2000); };
};
window.addEventListener("pagehide", () => { hotkeyStopped = true; clearTimeout(hotkeyReconnect); if (hotkeySocket) hotkeySocket.close(); });
window.addEventListener("pageshow", () => { if (hotkeyStopped) { hotkeyStopped = false; connectHotkeys(); } });
connectHotkeys();
const flushSettings = async () => {
	if (saving || !dirty) return;
	saving = true;
	dirty = false;
	const snapshot = structuredClone(settings);
		try {
		const response = await fetch("/api/settings", { method: "PUT", headers: { "Content-Type": "application/json", "X-L2D-Workbench-Request": "1" }, body: JSON.stringify(snapshot) });
		if (!response.ok) throw new Error(await response.text());
		revision = (await response.json()).revision;
		channel.postMessage({ type: "settings", settings: snapshot });
	} catch (error) { dirty = true; status(`设置保存失败：${error.message}`); }
	finally {
		saving = false;
		if (!dirty && pendingSettings) { const pending = pendingSettings; pendingSettings = null; applySettingsSnapshot(pending); }
		if (dirty && !saveTimer) saveTimer = setTimeout(() => { saveTimer = null; flushSettings(); }, 1500);
	}
};
const save = () => {
	dirty = true;
	clearTimeout(saveTimer);
	saveTimer = setTimeout(() => { saveTimer = null; flushSettings(); }, 300);
};
const applySettingsSnapshot = (data, initial = false) => {
	if (!data || typeof data.revision !== "number") return;
	if (saving || dirty) {
		if (!pendingSettings || data.revision > pendingSettings.revision) pendingSettings = data;
		return;
	}
	if (data.revision < revision || (!initial && data.revision === revision)) return;
	if (data.settings) {
		const previousModel = settings.model;
		const needsMigration = !isRender && !!data.settings.model && !!data.settings.mappings;
		settings = mergeSettings(data.settings);
		if (isRender) settings.model = renderModel;
		revision = data.revision;
		refreshForm(); applyBackground();
		if (!initial) updateTrackingTransport();
		if (!initial && previousModel !== settings.model) syncSelectedModel();
		if (needsMigration) save();
	} else if (initial && !isRender) {
		save();
	}
};
const refreshSettings = async (initial = false) => {
	if (!initial && (saving || dirty || settings.trackingTransport === "ws")) return;
	try {
		const response = await fetch("/api/settings", { cache: "no-store" });
		if (!response.ok) throw new Error(await response.text());
		const data = await response.json();
		if (!initial && settings.trackingTransport === "ws") return;
		applySettingsSnapshot(data, initial);
	} catch (error) { if (initial) status(`设置读取失败：${error.message}`); }
};
const applyBackground = () => { document.body.style.background = isRender ? "transparent" : ""; element("stage").style.background = isRender || settings.transparent ? "transparent" : settings.background; };
const ensureRenderer = async () => {
	if (app) return;
	if (!window.PIXI) throw new Error("Pixi.js 未加载");
	app = new PIXI.Application({ resizeTo: element("stage"), transparent: true, antialias: true, autoDensity: true, resolution: window.devicePixelRatio || 1 });
	element("stage").appendChild(app.view);
	app.ticker.add(() => {
		if (!model) return;
		const fit = Math.min(app.screen.width / model.internalModel.originalWidth, app.screen.height / model.internalModel.originalHeight) * settings.scale;
		model.scale.set(fit);
		model.x = app.screen.width * (0.5 + settings.x / 2);
		model.y = app.screen.height * (0.5 + settings.y / 2);
	});
};
const loadModel = async () => {
	const token = ++loading;
	const path = settings.model;
	if (!path) return false;
	try {
		status("正在加载模型…"); await ensureRenderer();

		const url = `/models/${path.split("/").map(encodeURIComponent).join("/")}`;
		const [definitionResponse, resourcesResponse] = await Promise.all([fetch(url), fetch(`/api/model-resources?${new URLSearchParams({ model: path })}`)]);
		if (!definitionResponse.ok || !resourcesResponse.ok) throw new Error("无法读取模型或动作资源");
		const definition = await definitionResponse.json();
		const resources = await resourcesResponse.json();
		definition.url = new URL(url, location.href).href;
		definition.FileReferences = definition.FileReferences || {};
		const refs = definition.FileReferences;
		refs.Expressions = refs.Expressions || [];
		refs.Motions = refs.Motions || {};
		const knownExpressions = new Set(refs.Expressions.map((entry) => entry.File));
		const knownMotions = new Set(Object.values(refs.Motions).flat().map((entry) => entry.File));
		for (const file of resources) {
			if (file.toLowerCase().endsWith(".exp3.json") && !knownExpressions.has(file)) refs.Expressions.push({ Name: `文件：${file}`, File: file });
			if (file.toLowerCase().endsWith(".motion3.json") && !knownMotions.has(file)) {
				const group = `文件：${file}`;
				if (!refs.Motions[group]) refs.Motions[group] = [{ File: file }];
			}
		}
		const next = await PIXI.live2d.Live2DModel.from(definition, { autoInteract: false });
		if (token !== loading) { next.destroy(); return false; }
		next.anchor.set(0.5);
		const applyMappings = (beforePhysics) => {
			const core = next.internalModel.coreModel;
			const interval = Math.max(1, Number(settings.blinkInterval) || 4);
			const duration = Math.min(interval, Math.max(0.08, Number(settings.blinkDuration) || 0.2));
			const phase = (Date.now() / 1000) % interval;
			const blink = settings.autoBlink && phase < duration ? (1 - Math.cos(2 * Math.PI * phase / duration)) / 2 : 0;
			for (const [name, mapping] of Object.entries(currentMappings())) {
				const pose = name.startsWith("angle") || name.startsWith("body");
				if (pose !== beforePhysics) continue;
				const source = { bodyX: "angleX", bodyY: "angleY", bodyZ: "angleZ" }[name] || name;
				const eye = name === "eyeLeft" || name === "eyeRight";
				const raw = eye && settings.autoBlink ? (faceFound && Number.isFinite(values[source]) ? values[source] : 1) * (1 - blink) : values[source];
				if (mapping.id && Number.isFinite(raw)) {
					let mapped = raw * Number(mapping.gain) + Number(mapping.offset);
					if (mapping.min !== null && mapping.min !== undefined) mapped = Math.max(Number(mapping.min), mapped);
					if (mapping.max !== null && mapping.max !== undefined) mapped = Math.min(Number(mapping.max), mapped);
					try { core.setParameterValueById(mapping.id, mapped); } catch { /* 模型不包含该参数 */ }
				}
			}
		};
		next.internalModel.on("afterMotionUpdate", () => applyMappings(true));
		next.internalModel.on("beforeModelUpdate", () => applyMappings(false));
		if (model) { app.stage.removeChild(model); model.destroy(); }
		model = next; loadedModelPath = path; activeExpression = null; app.stage.addChild(model); refreshHotkeys(); status(isRender ? "" : "模型已加载"); return true;
	} catch (error) { if (token === loading) status(`模型加载失败：${error.message}`); return false; }
};
let scanning = false;
let modelPaths = [];
const syncSelectedModel = async () => {
	if (!isRender) {
		const select = element("modelSelect");
		select.value = modelPaths.includes(settings.model) ? settings.model : "";
	}
	if (!settings.model || (!isRender && !modelPaths.includes(settings.model))) {
		loading++;
		if (model) { app.stage.removeChild(model); model.destroy(); model = null; }
		status(settings.model ? "所选模型未找到，请重新扫描或选择其他模型" : isRender ? "请在地址中指定 model 参数" : "请选择模型");
		return;
	}
	await loadModel();
};
const discoverModels = async () => {
	if (scanning) return;
	scanning = true;
	try {
		status("正在扫描模型目录…");
		const response = await fetch("/api/models", { cache: "no-store" });
		if (!response.ok) throw new Error(await response.text());
		modelPaths = await response.json();
		if (!isRender) {
			const select = element("modelSelect");
			select.replaceChildren(new Option(modelPaths.length ? "请选择模型" : "未找到模型", ""));
			for (const path of modelPaths) select.add(new Option(path, path));
			select.disabled = !modelPaths.length;
		}
		if (!modelPaths.length) {
			loading++;
			if (model) { app.stage.removeChild(model); model.destroy(); model = null; }
			status("模型目录中没有找到模型"); return;
		}
		await syncSelectedModel();
	} catch (error) { status(`扫描模型失败：${error.message}`); } finally { scanning = false; }
};
channel.onmessage = (event) => {
	if (event.data.type === "settings" && isRender) {
		const previousModel = settings.model;
		settings = mergeSettings(event.data.settings);
		settings.model = renderModel;
		applyBackground(); updateTrackingTransport();
		if (previousModel !== settings.model) syncSelectedModel();
	} else if (event.data.type === "ready" && !isRender) channel.postMessage({ type: "settings", settings });
	
};
let transportMode = "";
let transportGeneration = 0;
let transportTimer = null;
let transportSocket = null;
let transportAbort = null;
const showTrackingError = (message) => {
	faceFound = false;
	if (!isRender) element("trackingStatus").textContent = message;
};
const applyFrame = (frame) => {
	faceFound = frame.found;
	if (!isRender) {
		let message = "摄像头未启动";
		if (frame.error) message = `追踪失败：${frame.error}`;
		else if (frame.stopping) message = "正在释放摄像头…";
		else if (frame.found) message = "正在追踪面部";
		else if (frame.running && frame.phase === "waiting_frame" && frame.phase_age_ms > 5000) message = "摄像头超过 5 秒未返回画面，设备可能已断开或系统读取被阻塞";
		else if (frame.running && frame.phase === "processing" && frame.phase_age_ms > 5000) message = "面部识别超过 5 秒未返回结果";
		else if (frame.running && frame.last_capture_age_ms !== null && frame.last_capture_age_ms < 2000) message = "摄像头运行中，未检测到人脸";
		else if (frame.running && frame.phase === "opening_camera") message = "正在打开摄像头…";
		else if (frame.running && frame.phase === "initializing_detector") message = "正在初始化面部识别…";
		else if (frame.running) message = "正在等待摄像头画面…";
		element("trackingStatus").textContent = message;
	}
	if (frame.found && frame.values) {
		for (const [name, raw] of Object.entries(frame.values)) {
			const adjusted = raw * (settings.mirror && (name === "angleX" || name === "angleZ") ? -1 : 1);
			values[name] = values[name] === undefined ? adjusted : values[name] * settings.smoothing + adjusted * (1 - settings.smoothing);
		}
	}
};
const stopTrackingTransport = () => {
	transportGeneration++;
	clearTimeout(transportTimer);
	transportTimer = null;
	if (transportAbort) transportAbort.abort();
	transportAbort = null;
	if (transportSocket) transportSocket.close();
	transportSocket = null;
	transportMode = "";
};
const updateTrackingTransport = () => {
	const mode = settings.trackingTransport === "ws" ? "ws" : "poll";
	if (transportMode === mode) return;
	stopTrackingTransport();
	transportMode = mode;
	const generation = transportGeneration;
	if (mode === "poll") {
		const poll = async () => {
			if (generation !== transportGeneration) return;
			const controller = new AbortController();
			transportAbort = controller;
			try {
				const response = await fetch("/api/frame", { cache: "no-store", signal: controller.signal });
				if (!response.ok) throw new Error(`HTTP ${response.status}`);
				const frame = await response.json();
				if (generation === transportGeneration) applyFrame(frame);
			} catch (error) {
				if (generation === transportGeneration) showTrackingError(`连接后端失败：${error.message}`);
			}
			if (generation === transportGeneration) transportTimer = setTimeout(poll, 33);
		};
		poll();
	} else {
		const connect = () => {
			if (generation !== transportGeneration) return;
			const protocol = location.protocol === "https:" ? "wss:" : "ws:";
			const socket = new WebSocket(`${protocol}//${location.host}/api/frame/ws`);
			transportSocket = socket;
			socket.onmessage = (event) => {
				if (generation !== transportGeneration) return;
				try { const message = JSON.parse(event.data); if (message.type === "settings") applySettingsSnapshot(message); else applyFrame(message); } catch { showTrackingError("追踪数据格式错误"); }
			};
			socket.onclose = () => {
				if (generation !== transportGeneration) return;
				showTrackingError("WebSocket 已断开，正在重连…");
				transportTimer = setTimeout(connect, 2000);
			};
		};
		connect();
	}
};
window.addEventListener("pagehide", stopTrackingTransport);
window.addEventListener("pageshow", updateTrackingTransport);
if (!isRender) {
	let cameraDevices = [];
	const drawHotkeys = () => {
		const container = element("hotkeys");
		container.replaceChildren();
		const entries = Array.isArray(settings.hotkeys[settings.model]) ? settings.hotkeys[settings.model] : [];
		const manager = loadedModelPath === settings.model ? model?.internalModel.motionManager : null;
		const actions = [];
		for (const [group, motions] of Object.entries(manager?.definitions || {})) {
			(motions || []).forEach((motion, index) => actions.push({ label: `动作：${group} / ${motion.File || index}`, action: { type: "motion", group, index } }));
		}
		for (const expression of manager?.expressionManager?.definitions || []) actions.push({ label: `表情：${expression.Name}`, action: { type: "expression", name: expression.Name } });
		actions.push({ label: "清除表情", action: { type: "resetExpression" } });
		for (const item of entries) {
			const box = document.createElement("div"); box.className = "hotkey-item";
			const select = document.createElement("select"); select.setAttribute("aria-label", "动作或表情");
			select.add(new Option("请选择动作或表情", ""));
			for (const option of actions) select.add(new Option(option.label, JSON.stringify(option.action)));
			const selected = JSON.stringify(item.action);
			if (item.action && !actions.some((option) => JSON.stringify(option.action) === selected)) select.add(new Option("原动作不可用", selected));
			select.value = item.action ? selected : "";
			select.onchange = () => { item.action = select.value ? JSON.parse(select.value) : null; save(); };
			const input = document.createElement("input"); input.readOnly = true; input.placeholder = "点击后按组合键"; input.value = (item.keys || []).join(" + "); input.setAttribute("aria-label", "设置热键");
			const capture = new Set();
			input.onfocus = () => { capture.clear(); input.value = "请按组合键"; setHotkeyCapture(true); };
			input.onkeydown = (event) => { event.preventDefault(); event.stopPropagation(); if (!event.repeat) capture.add(event.code); input.value = [...capture].join(" + "); };
			input.onkeyup = (event) => {
				event.preventDefault(); event.stopPropagation();
				const keys = [...capture].sort();
				if (keys.some((code) => !supportedHotkeyCode(code))) { status("组合键包含暂不支持的按键"); input.value = (item.keys || []).join(" + "); }
				else if (keys.length && entries.some((other) => other !== item && Array.isArray(other.keys) && other.keys.length === keys.length && keys.every((code) => other.keys.includes(code)))) { status("该组合键已被当前模型使用"); input.value = (item.keys || []).join(" + "); }
				else if (keys.length) { item.keys = keys; input.value = keys.join(" + "); save(); }
				capture.clear(); input.blur();
			};
			input.onblur = () => { capture.clear(); input.value = (item.keys || []).join(" + "); setHotkeyCapture(false); };
			const row = document.createElement("div"); row.className = "row";
			const enabled = document.createElement("button"); enabled.type = "button"; enabled.className = "secondary"; enabled.textContent = item.enabled ? "已启用" : "已停用";
			enabled.onclick = () => { item.enabled = !item.enabled; save(); drawHotkeys(); };
			const play = document.createElement("button"); play.type = "button"; play.className = "secondary"; play.textContent = "试运行"; play.onclick = () => { if (item.action) triggerHotkey(item.action); else status("请先选择动作或表情"); };
			const remove = document.createElement("button"); remove.type = "button"; remove.className = "secondary"; remove.textContent = "删除"; remove.onclick = () => { entries.splice(entries.indexOf(item), 1); save(); drawHotkeys(); };
			row.append(enabled, play, remove); box.append(select, input, row); container.appendChild(box);
		}
	};
	refreshHotkeys = drawHotkeys;
	element("addHotkey").onclick = () => {
		if (!settings.model || !model || loadedModelPath !== settings.model) { status("请先选择并加载模型"); return; }
		if (!Array.isArray(settings.hotkeys[settings.model])) settings.hotkeys[settings.model] = [];
		settings.hotkeys[settings.model].push({ enabled: true, keys: [], action: null }); save(); drawHotkeys();
	};
	const updateCameraSelection = () => {
		const select = element("cameraDevice");
		const selected = settings.cameraDevice || "";
		select.replaceChildren(new Option(cameraDevices.length ? "请选择摄像头" : "未找到摄像头", ""));
		for (const device of cameraDevices) {
			const duplicates = cameraDevices.filter((item) => item.name === device.name).length;
			const label = duplicates > 1 ? `${device.name} (${device.id})` : device.name;
			select.add(new Option(label, device.id));
		}
		if (selected && !cameraDevices.some((device) => device.id === selected)) {
			const missing = new Option("已选择的摄像头不可用", selected);
			missing.disabled = true; select.add(missing);
		}
		select.value = selected;
	};
	const loadCameras = async () => {
		try {
			const response = await fetch("/api/cameras", { cache: "no-store" });
			if (!response.ok) throw new Error(await response.text());
			cameraDevices = await response.json();
			if (!settings.cameraDevice && Number.isInteger(settings.camera) && cameraDevices[settings.camera]) {
				settings.cameraDevice = cameraDevices[settings.camera].id;
				delete settings.camera; save();
			}
			updateCameraSelection();
		} catch (error) { status(`摄像头列表读取失败：${error.message}`); }
	};
	const updateRenderLink = () => { element("renderLink").href = settings.model ? `/render.html?${new URLSearchParams({ model: settings.model })}` : "/render.html"; };
	const numeric = ["blinkInterval", "blinkDuration", "smoothing", "scale", "x", "y"];
	const bind = () => {
		updateRenderLink();
		updateCameraSelection();
		drawHotkeys();
		for (const id of ["trackingTransport", "autoStartCamera", "autoBlink", "blinkInterval", "blinkDuration", "smoothing", "scale", "x", "y", "background", "transparent", "mirror"]) {
			const field = element(id);
			if (field.type === "checkbox") field.checked = settings[id]; else field.value = settings[id];
			if (numeric.includes(id) && element(`${id}Value`)) element(`${id}Value`).textContent = settings[id];
			field.oninput = () => { settings[id] = field.type === "checkbox" ? field.checked : numeric.includes(id) ? Number(field.value) : field.value; if (numeric.includes(id) && element(`${id}Value`)) element(`${id}Value`).textContent = settings[id]; applyBackground(); if (id === "trackingTransport") updateTrackingTransport(); save(); };
		}
		const container = element("mappings"); container.replaceChildren();
		const mappings = settings.modelMappings[settings.model] || structuredClone(defaultMappings);
		for (const [name, mapping] of Object.entries(mappings)) {
			const label = document.createElement("div"); label.className = "map-label"; label.textContent = mapping.label; container.appendChild(label);
			const row = document.createElement("div"); row.className = "map";
			for (const field of ["id", "gain", "offset"]) {
				const input = document.createElement("input"); input.type = field === "id" ? "text" : "number"; input.step = "0.1"; input.placeholder = field === "id" ? "参数 ID" : field === "gain" ? "倍率" : "偏移"; input.title = input.placeholder; input.value = mapping[field];
				input.disabled = !settings.model;
				input.onchange = () => { if (!settings.modelMappings[settings.model]) settings.modelMappings[settings.model] = mappings; mappings[name][field] = field === "id" ? input.value : Number(input.value); save(); }; row.appendChild(input);
			}
			container.appendChild(row);
			const limits = document.createElement("div"); limits.className = "limits";
			for (const field of ["min", "max"]) {
				const label = document.createElement("label"); label.textContent = field === "min" ? "下限" : "上限";
				const input = document.createElement("input"); input.type = "number"; input.step = "any"; input.placeholder = "不限制"; input.value = mapping[field] ?? "";
				input.disabled = !settings.model;
				input.onchange = () => {
					const value = input.value === "" ? null : Number(input.value);
					const other = mappings[name][field === "min" ? "max" : "min"];
					if ((value !== null && !Number.isFinite(value)) || (value !== null && other !== null && other !== undefined && (field === "min" ? value > other : value < other))) {
						input.value = mappings[name][field] ?? ""; status("参数下限不能大于上限"); return;
					}
					if (!settings.modelMappings[settings.model]) settings.modelMappings[settings.model] = mappings;
					mappings[name][field] = value; save();
				};
				label.appendChild(input); limits.appendChild(label);
			}
			container.appendChild(limits);
		}
	};
	const command = async (path) => {
		try { const response = await fetch(path, { method: "POST", headers: { "X-L2D-Workbench-Request": "1" } }); if (!response.ok) throw new Error(await response.text()); }
		catch (error) { status(`操作失败：${error.message}`); }
	};
	window.loadCameraDevices = loadCameras;
	refreshForm = bind;
	bind();
	element("refreshCameras").onclick = loadCameras;
	element("cameraDevice").onchange = () => { settings.cameraDevice = element("cameraDevice").value; delete settings.camera; save(); };
	element("rescan").onclick = () => { discoverModels(); channel.postMessage({ type: "rescan" }); };
	element("modelSelect").onchange = () => { settings.model = element("modelSelect").value; migrateMappings(settings); bind(); save(); syncSelectedModel(); };
	element("resetMappings").onclick = () => { if (!settings.model) { status("请先选择模型"); return; } settings.modelMappings[settings.model] = normalizeMappings(); bind(); save(); };
	element("calibrate").onclick = () => command("/api/calibrate");
	element("resetCalibration").onclick = () => command("/api/reset-calibration");
	element("start").onclick = async () => { const button = element("start"); button.disabled = true; try { if (!settings.cameraDevice) { status("请先选择摄像头"); return; } await command(`/api/start?camera=${encodeURIComponent(settings.cameraDevice)}`); } finally { button.disabled = false; } };
	element("stop").onclick = () => command("/api/stop");
}
applyBackground();
refreshSettings(true).then(() => { updateTrackingTransport(); if (isRender) { syncSelectedModel(); channel.postMessage({ type: "ready" }); } else { discoverModels(); window.loadCameraDevices(); } });
setInterval(() => refreshSettings(), 2000);
