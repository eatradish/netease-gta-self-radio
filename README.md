# 网易云 GTA 自电台 / Netease GTA Self Radio

> 非官方项目，与网易云音乐、Rockstar Games 及 GTA 无关联。

把网易云音乐的“我喜欢的音乐”歌单通过 WinFsp 挂载为只读虚拟盘，供 GTA V（传承版）和 GTA V Enhanced（增强版）的 Self Radio 使用。

## 功能

- 未登录时自动显示登录二维码，过期后自动刷新；也可读取本机网易云音乐客户端的登录状态
- 显示红心歌单、缓存和在线状态
- 将歌单挂载为只读虚拟盘 `N:`，按需读取在线音频或本地缓存
- 为在线 MP3 和本地缓存 M4A 写入标题、歌手等标签
- 自动为 GTA V 和 GTA V Enhanced 的 User Music 目录创建快捷方式
- 原生 Win32 界面；设置页可安装/卸载 WinFsp、管理开机自启和快捷方式

## 使用要求

- Windows 10/11 x64
- 网易云音乐账号
- 使用“客户端登录”时，需要本机网易云音乐客户端已经登录
- GTA V 或 GTA V Enhanced
- WinFsp 可在程序设置页中安装

## 使用方法

1. 运行 `NeteaseGtaSelfRadio.exe`。如果 exe 位于其他目录，程序会自动复制到 `%LOCALAPPDATA%\NeteaseGtaSelfRadio\` 后启动。
2. 未登录时主界面左侧会自动显示登录二维码，用网易云音乐 App 扫码；也可以点击“客户端登录”，读取本机已登录的网易云音乐客户端。
3. 登录后主界面会显示红心歌单统计和曲目列表；点击“刷新歌单”可重新读取。
4. 打开“设置”。如果 WinFsp 未安装，点击“安装 WinFsp”；安装完成后程序会自动挂载 `N:`。需要移除 WinFsp 时点击“卸载 WinFsp”，程序会退出，完成后重新打开即可。
5. 确认主界面显示 `N:` 已挂载后，启动 GTA V 或 GTA V Enhanced，在音乐/音频设置中执行“完整扫描音乐”。
6. 进入 Self Radio 电台即可播放歌单歌曲。刷新歌单或新增歌曲后，如果 GTA 中没有出现新歌，重新执行“完整扫描音乐”即可。

## 设置

设置页还提供以下操作：

- 打开 GTA 音乐目录（存在传承版/增强版目录时一并打开）
- 安装 / 移除开机自启
- 清理快捷方式

登录会话和歌单缓存保存在 `%LOCALAPPDATA%\NeteaseGtaSelfRadio\data`。

## 命令行

- `NeteaseGtaSelfRadio.exe --install-startup`：创建开机自启快捷方式
- `NeteaseGtaSelfRadio.exe --remove-startup`：移除开机自启
- `NeteaseGtaSelfRadio.exe --uninstall`：移除开机自启和 GTA User Music 快捷方式；不会删除登录数据、exe 或 WinFsp
