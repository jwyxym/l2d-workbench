use std::{
	env,
	fs,
	io,
	path::PathBuf,
	process::{Command, ExitStatus},
};

fn main() -> io::Result<()> {
	println!("cargo:rerun-if-changed=build.rs");
	if env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() { return Ok(()); }
	let root: PathBuf = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").ok_or_else(|| io::Error::other("缺少 CARGO_MANIFEST_DIR"))?);
	let web: PathBuf = root.join("web");
	let dependencies: PathBuf = web.join("node_modules");
	let vite: PathBuf = web.join("node_modules/vite/bin/vite.js");
	let output: PathBuf = root.join("dist/index.html");
	for source in ["web/index.html", "web/app.js", "web/style.css", "web/vite.config.mjs", "web/package.json", "web/package-lock.json", "web/vendor/live2dcubismcore.min.js"] {
		println!("cargo:rerun-if-changed={source}");
	}
	if !dependencies.is_dir() {
		let npm: &str = if cfg!(windows) { "npm.cmd" } else { "npm" };
		let install_status: ExitStatus = Command::new(npm)
			.current_dir(&web)
			.args(["ci", "--ignore-scripts", "--no-audit", "--no-fund"])
			.status()?;
		if !install_status.success() { return Err(io::Error::other(format!("npm 安装依赖失败：{install_status}"))); }
	}
	if !vite.is_file() { return Err(io::Error::other("未找到 Vite，请检查 web/node_modules 中的依赖")); }
	let status: ExitStatus = Command::new("node")
		.current_dir(&web)
		.arg(&vite)
		.args(["build", "--configLoader", "runner"])
		.status()?;
	if !status.success() { return Err(io::Error::other(format!("Vite 构建失败：{status}"))); }
	let _: fs::Metadata = fs::metadata(&output).map_err(|error: io::Error| {
		io::Error::new(error.kind(), format!("未找到前端构建产物 {}：{error}", output.display()))
	})?;
	Ok(())
}
