# 网易云 GTA 自电台 — Rust 单文件版

> 非官方项目，与网易云音乐、Rockstar Games 及 GTA 无关联。

将网易云音乐的“我喜欢的音乐”歌单通过 WinFsp 挂载为只读虚拟盘，供 GTA V Enhanced 的 Self Radio 扫描为自定义电台。

当前实现已改用现有 Rust 库：

- `ncm-api-rs`：网易云 API（QR 登录、账号、歌单、歌曲详情、播放地址）
- `windows-sys`：Win32 原生窗口与控件（不再启动本地 HTTP 服务、不再打开浏览器）
- `dirs`：Windows 标准用户目录
- `WinFsp`：通过 `winfsp-x64.dll` 的 FUSE API 挂载只读虚拟盘（`libloading` 动态加载）

## 单文件

release 可执行文件：

`%LOCALAPPDATA%\NeteaseGtaSelfRadio\NeteaseGtaSelfRadio.exe`

- 原生 Win32 界面已内置，无 Web 服务/浏览器页面
- 已内嵌 WinFsp 2.2.26323 MSI；缺少 WinFsp 时由用户在界面点击“安装 WinFsp”，安装成功后自动挂载虚拟盘
- 运行时不需要 Node 或 Python
- WinFsp 的实际驱动仍由系统安装；本机已经安装

运行时数据目录为 `%LOCALAPPDATA%\NeteaseGtaSelfRadio\data`，包括 `session.json` 和 `station.json`。首次启动时如果发现旧版 `NeteaseSelfRadio` 数据目录，会自动迁移登录数据和歌单状态。

exe 如果从其他目录运行，会自动复制到 `%LOCALAPPDATA%\NeteaseGtaSelfRadio\NeteaseGtaSelfRadio.exe` 再启动；因此可以直接运行下载到的单文件。测试时可用 `NETEASE_SELFRADIO_NO_RELOCATE=1` 禁用。

## 运行与维护

- `NeteaseGtaSelfRadio.exe --install-startup`：创建开机自启快捷方式。
- `NeteaseGtaSelfRadio.exe --remove-startup`：移除开机自启。
- `NeteaseGtaSelfRadio.exe --uninstall`：移除开机自启和 GTA User Music 快捷方式；登录数据、exe 和 WinFsp 不会自动删除。

## 已验证

- `ncm-api-rs` 读取账号、歌单、歌曲详情、歌曲 URL 成功
- 精确结果：204 首红心歌单；33 首完整缓存、17 首部分缓存、154 首未缓存；在线 203 首、不可用 1 首
- 单 exe（位于 LocalAppData）通过 WinFsp FUSE 挂载 `N:`，203 个文件
- 从 `N:` 读取在线 MP3 与本地 M4A 均成功，字节大小和文件头正确
- 客户端会话登录、QR 扫码登录实测成功
- 原生 Win32 界面已实测：账号与挂载状态、WinFsp 状态与“安装 WinFsp”按钮、歌单统计、204 首曲目列表、扫码按钮、二维码显示、刷新与管理按钮
- 界面已启用 Common Controls v6 视觉样式与微软雅黑 UI；登录后空白二维码区域改为“已登录”占位提示
- 设置类操作集中在独立的“设置”子窗口中：WinFsp 状态、安装/卸载 WinFsp、打开 GTA 音乐目录、开机自启、清理快捷方式；卸载 WinFsp 时程序会退出，完成后重新打开即可
- GTA V Enhanced 中重新执行“完整扫描音乐”后，`usertracks.dbs` 刷新为 203 首（203 条 `N:\` 路径，33 个 `.m4a`、170 个 `.mp3`）
- GTA 内实测：未缓存在线曲目、缓存不完整回退在线曲目，以及完整缓存 M4A《二十二》（序号 64）均正常播放
- 标签：在线 MP3 使用 `id3` crate 写入 ID3v2.3 标题/歌手/专辑；本地缓存 M4A 在内存中重写 iTunes 标签（不往 `User Music` 写音频、不生成磁盘副本）；203 首已用 `mutagen` 全部解析并核对标题/歌手
- 标签会改变虚拟文件大小，因此更新标签后 GTA 需要重新执行一次“完整扫描音乐”
- 重启 GTA 并完整扫描后，Q 电台轮盘中已能正常显示歌曲名称
- exe 从其他目录启动时会自动复制到 `%LOCALAPPDATA%\NeteaseGtaSelfRadio` 并重新启动；界面包含“GTA 实际来源”列
- `--install-startup` 创建的快捷方式已实测指向安装目录并带 `--startup` 参数
- 界面安装实测：卸载 WinFsp 后启动 exe，界面显示“WinFsp 未安装 · N: 未挂载”；点击“安装 WinFsp”后内嵌 MSI 安装恢复 WinFsp 2.2.26323，并自动重新挂载 `N:`（203 首）。系统默认 UAC 设置下 `msiexec` 可能静默提升，不一定出现可见弹窗

## 构建

本机开发使用工作区内的本地 Rust 工具链；普通环境可直接 `cargo build --release`。依赖通过工作区的 `.cargo` 镜像配置获取，release 使用静态 CRT。

```powershell
cargo build --release
```

构建产物为 `target\release\NeteaseGtaSelfRadio.exe`。

## 许可证

本项目以 GPL-3.0 发布，详见 [LICENSE](LICENSE)。

内嵌的 WinFsp 安装包来自 WinFsp 官方发布，遵循其原始许可；本项目与 WinFsp 作者无关联。
