# Arke Pilot

基于 **Arke** 内核（`arke-core` / `arke-platform` / `arke-ui`）构建的 **Material Design 3** 风格高速文件管理器外壳，参考 File Pilot 的多窗格标签交互并采用全局 M3 Emphasized 动画曲线。

> **开源协议说明 / License**: 本项目与上游 [Arke](https://github.com/Koimsurai/Arke) 保持完全一致，采用 **[AGPL-3.0-only](../../LICENSE)** 开源协议发布。任何基于本项目的修改或分发同样须遵守 AGPL-3.0 条款。

## 主要特性

- **多窗格分栏与标签拖拽**：支持任意方向拆分窗格、标签页在窗格间拖拽停靠、窗口外边缘全局分栏、平滑关闭动画与共享滑动选中胶囊
- **Material Design 3 视觉与动效**：全量 M3 Emphasized 缓动曲线（`cubic-bezier(0.05, 0.70, 0.10, 1.00)`）、动态莫奈取色、深色纯黑深度调节（`surface_depth`）、形变搜索框、M3 花瓣加载器与惯性平滑滚轮
- **文件树与异步目录枚举**：支持行内展开文件树、详细信息/列表/中大超大图标六级缩放、图片缩略图异步预览、休眠机械硬盘非阻塞加载
- **高效文件操作与撤回**：支持新建文件夹即时行内重命名（失焦自动提交、`Esc` 取消）、`Ctrl+Z` 撤回（重命名 / 新建 / 复制 / 移动 / 从回收站还原）、自定义全部快捷键与常用右键操作收藏置顶

## 跨平台支持（Windows / macOS / Linux）

| 平台 | 状态 | 配置路径 | 说明 |
| --- | --- | --- | --- |
| **Windows x64** | 完整支持 | `%APPDATA%\Arke\pilot-settings.json` | 支持系统外壳右键菜单、回收站撤回、管理员运行、Inno Setup 安装包（默认可安装到 `D:\ruanjian\ArkePilot`） |
| **macOS (arm64 / x64)** | 已适配发布 | `~/Library/Application Support/Arke/pilot-settings.json` | 通过 `open` / `Terminal` 集成文件与终端操作 |
| **Linux (x86_64)** | 已适配发布 | `$XDG_CONFIG_HOME/arke/pilot-settings.json` | 通过 `xdg-open` 与系统终端集成，提供 `.desktop` 启动入口 |

## 本地构建与打包

```bash
# 本地开发构建
cargo build -p arke-pilot

# 优化发布构建（无控制台窗口，opt-level = 3）
cargo build -p arke-pilot --profile release-fast

# Windows 安装包（需安装 Inno Setup 6.6+）
iscc /DAppVersion=0.12.1 /DSourceExe=..\target\release\arke-pilot.exe /O..\dist installer\arke-pilot.iss
```

## 自动多平台发布（GitHub Actions）

仓库已包含 [`.github/workflows/pilot-release.yml`](../../.github/workflows/pilot-release.yml)，推送 `pilot-v*` 标签后将自动构建并发布 Windows 安装包 / 便携包、macOS（arm64 & x64）`.app` 压缩包以及 Linux `x86_64` `.tar.gz` 到 GitHub Releases：

```bash
git tag pilot-v0.12.1
git push origin pilot-v0.12.1
```
