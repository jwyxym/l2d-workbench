# l2d-workbench

**用一台摄像头，让你的 Live2D 模型动起来。**

l2d-workbench 是一个本地运行的 Live2D 工作台。把模型放进模型目录，在浏览器里就能预览角色、校准面部追踪、为动作和表情绑定热键。准备好后，打开独立的透明渲染页，把角色放进 OBS 等支持浏览器来源的工具里。

**[下载 Windows x86_64 版](https://github.com/jwyxym/l2d-workbench/releases/latest)** · [快速上手](#快速上手) · [从源码运行](#从源码运行)

![l2d-workbench 工作台：左侧预览 Live2D 模型，右侧是模型选择和面部追踪设置](docs/images/workspace.png)

## 功能亮点

- **让角色跟着你动。** 用本地摄像头追踪头部姿态、双眼开合、嘴部和眉毛；支持姿态校准、水平镜像和平滑调节。自动眨眼可以单独开启，间隔和持续时间都可调整。
- **让追踪适配你的模型。** 为每个模型分别配置参数 ID、倍率、偏移和上下限。身体姿态可由头部动作带动，不必让所有模型共用一套映射。
- **一个热键，切换动作或表情。** 从模型提供的动作和表情中选择要绑定的项目，在面板里先试运行；Windows 支持全局组合键，切到其他窗口后也可以触发。
- **设置和直播画面分开。** 工作台可以调整模型大小、位置和预览背景；纯渲染页不显示设置面板，背景透明，方便叠加到直播场景。

## 界面截图

### 动作热键与参数映射

![动作与表情面板中的热键示例，以及下方的参数映射面板](docs/images/hotkeys-and-mapping.png)

### 透明纯渲染页

<img src="docs/images/render.png" width="420" alt="透明纯渲染页，仅显示 Live2D 角色">

截图为项目实际运行画面。演示角色为 Live2D 官方示例 [桃濑日和](https://www.live2d.com/zh-CHS/learn/sample/momose-hiyori/)，模型素材不随本项目分发。

## 快速上手

1. 从 [GitHub Releases](https://github.com/jwyxym/l2d-workbench/releases/latest) 下载并解压 `l2d-workbench-windows-x86_64.zip`。
2. 将完整的 Live2D 模型文件夹放到程序旁的 `models` 目录。程序会递归查找 `*.model3.json`；请保留 `.moc3`、贴图、动作和表情等资源原有的相对路径。
3. 双击运行 `l2d-workbench.exe`，保持程序窗口开启，在浏览器访问 [http://127.0.0.1:17865/](http://127.0.0.1:17865/)，从「模型选择」加载角色。运行后才添加的模型，可以点击「重新扫描模型」。
4. 如果需要面部追踪，在「面部追踪」中选中摄像头并点击「启动摄像头」。识别到人脸后，正视镜头并点击「校准当前姿态」，将此时的头部姿态设为基准。不启动摄像头也可以预览模型、试运行模型动作。
5. 要接入 OBS，先选好模型，再打开工作台右上角的「纯渲染页」。复制带 `model` 参数的完整网址，在同一台电脑的 OBS 中添加「浏览器」来源并粘贴地址，然后按场景需要设置宽高。

> 服务只监听本机地址 `127.0.0.1:17865`，请在运行程序的同一台电脑上打开设置页和渲染页。Windows 正式版会在程序目录内创建 `config.db` 保存配置；更新版本时可保留旧的 `models` 目录和 `config.db`。

## 从源码运行

以下命令在 Windows PowerShell 中执行。需要 Rust stable（MSVC 工具链）、Visual Studio C++ 生成工具和 Node.js 22.12+（22.x LTS）。在仓库根目录执行：

```powershell
New-Item -ItemType Directory -Force assets | Out-Null
curl.exe --fail --location --output assets/face_landmarker.task https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task
npm --prefix web ci --ignore-scripts
cargo run --locked
```

运行后打开 [设置页](http://127.0.0.1:17865/)。调试模式从仓库根目录下的 `models` 读取模型。需要打包时执行 `cargo build --release --locked`，正式版会将前端和追踪用的模型资源嵌入可执行文件。

后端使用 **Rust / Axum** 提供本地服务，**MediaPipe** 处理面部追踪，**SQLite** 保存设置；前端通过 **PixiJS / pixi-live2d-display** 渲染 Live2D 模型。