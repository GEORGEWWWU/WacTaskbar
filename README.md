# WacTaskbar

使用 Rust、Win32 和 Windows Composition 实现的 Windows 11 悬浮任务栏，当前版本为 0.1.0。

## 运行

双击便携版 WacTaskbar.exe。程序隐藏系统任务栏并预留 48 DIP 的底部工作区。通过右键菜单退出后恢复系统任务栏。独立恢复进程会在主进程意外结束后恢复系统任务栏及其原有自动隐藏设置。

紧急恢复可运行以下命令。

```powershell
.\WacTaskbar.exe --restore
```

Ctrl+Alt+Shift+F12 也可退出。该快捷键可能与其他软件冲突。

## 当前交互

- 开始、搜索、通知与日历入口。文件资源管理器按系统实际固定和运行状态显示。
- 透明、纯色、低着墨亚克力三种材质。右键任务栏空白处切换。
- 按 Explorer 的 Taskband 固定记录导入 Shell 项目，覆盖普通快捷方式、隐式快捷方式和打包应用，结合 AppUserModelID、包身份与程序路径匹配运行窗口。
- 运行状态与活动窗口指示，点击切换或最小化，多窗口分组选择。
- 悬停后显示 DWM 实时缩略图，可点击切换或通过右上角关闭窗口。
- 固定图标右键提供新窗口、关闭窗口以及系统可提供的最近使用目标。
- 中键打开新窗口，固定图标可左右拖动调整 WacTaskbar 中的顺序。
- 拖入 EXE 或快捷方式可固定到 WacTaskbar。顺序及新增快捷方式保存在 EXE 旁的 .layout 文件和 .pins 目录中。

窗口变化通过 Shell/WinEvent 事件更新，固定项文件和窗口状态每两秒进行一次补偿同步。图标按 Explorer 的 Taskband 记录顺序显示，本地拖动顺序优先。解析失败时保留上一次成功的固定列表。Taskband 属于 Explorer 内部格式，系统更新后仍需验证兼容性。

## 兼容性边界

这是持续开发中的自定义任务栏。当前版本仍有以下差异。

- 缩略图同屏数量受显示器宽度限制，超出的窗口可从分组列表中选择。
- 最近使用目标通过 IApplicationDocumentLists 读取，应用的完整自定义 Jump List 任务尚未实现。
- 应用进度、角标、缩略图工具栏、系统托盘、输入法和无障碍键盘导航尚未完整接入。
- 本地固定和拖动顺序仅作用于 WacTaskbar，当前不回写 Explorer 的固定项。
- 部分宿主窗口、浏览器应用模式或缺少身份信息的程序仍可能无法完全匹配。
- 当前仅在主显示器验证，尚未完成多显示器、其他 DPI 及完整全屏程序矩阵验证。

因此当前版本还未达到 Windows 原生任务栏的全部功能等价。

## 构建

需要 Windows、MSVC Rust 工具链、Visual Studio C++ 生成工具和 Windows 10/11 SDK。

```powershell
cargo build --locked --release
cargo clippy --locked --release --all-targets -- -D warnings
cargo test --locked --release -- --test-threads=1
```

生成文件位于 target/release/WacTaskbar.exe。C 运行库静态链接，运行时使用 Windows 自带的系统组件。

应用图标的 SVG 源文件、PNG 预览和多尺寸 ICO 位于 assets。
