# `arke-pilot` 待办清单

## 第 3 轮（2026-12-08 记录）— 已落地
全部 11 项已实现：开合统一 Emphasized、弹窗纯色不透明、`下拉菜单.ecproj` 抽拉式弹层、`0x887A002D` 日志静默、去掉标签底部横线、边栏/分页栏无描边 + 共享滑动胶囊、文件行选中纯色 + 3px 间距、树箭头 26px 热区 + 90° 旋转、底栏递归子文件夹过滤、单击路径栏编辑、设置页 Switch/Slider/Tab 动效。
- 已验证：`cargo test`（10 通过）、`cargo clippy`（0 错误）
- **未完成**：`cargo build` + 3s 冒烟启动 + 完成通知（用户叫停时中断）

---

## 第 4 轮（2026-12-08 20:11 & 20:49 记录）— 已落地

1. **设置页加圆角**：`modal_drawer_shell` 外层裁切容器与内层卡片同步保持 `24px` 圆角（`widgets.rs`、`settings_modal.rs`）
2. **设置页加滚动条**：右侧可拖动的 M3 风格垂直滚动杆
3. **鼠标滚轮平滑滚动**：滚轮滚动走 Emphasized 曲线插值，不能直接跳（文件列表、设置页、边栏）
4. **拖动条改 Material 样式**：Slider 按 M3 Expressive 规范（粗轨道 + 竖条手柄 + 手柄两侧留缝）
5. **新开窗口/新建标签也要动画**：新标签出现、新 pane 出现都要 Emphasized 进场
6. **分页拖放后比例动画**：放开 tab 分屏后，各 pane 的 split ratio 从旧值沿 Emphasized 过渡到新值（不是瞬间跳）
7. **列头细分隔线 + 可拖动列宽**（参考图 1）：名称 / 类型 / 修改日期 / 大小 列头之间加 1px 细竖线，可拖动调整列宽，行内容同步
8. **右键菜单重做**：
   - 顶部一排横向图标按钮：重命名、复制、剪切、新建文件夹、粘贴
   - 下方直接复用系统 Shell 右键菜单内容（`IContextMenu` / `QueryContextMenu` 枚举系统菜单项）
9. **双击面包屑层级弹出该层路径面板**（参考图 2、3）：
   - 悬停面包屑显示提示卡（完整路径 + 右键「路径选项」/ 中键「在标签中打开」）
   - 双击层级弹出浮层：顶部可编辑路径（全选）+ 前进/后退/上级/关闭，下方列出该层子项，底部快捷键提示（Up/Down 导航、Enter 使用、Tab 展开、Ctrl+Enter 在面板打开、Esc 关闭）
10. **底栏背景改渐变模糊**（参考图 4）：去掉文件区底部的实心深色底栏，改为从底部向上的黑色渐变 + 模糊叠在列表上
11. **Bug：视图/图标大小弹窗里的滑条只能点不能拖**：`drawer_shell` 裁切/重排后 `m3_slider` 的 canvas 拖拽捕获失效，需修复
12. **放大右上角窗口控制按钮**：最小化、最大化/还原、关闭按钮做大一些，便于点击
13. **M3 焦点形状形变**：搜索栏、过滤栏、路径栏未点击时为圆角胶囊，获得焦点后平滑形变为圆角矩形
14. **补全文件操作快捷键**：补充删除（`Delete`）、永久删除（`Shift+Delete`）、重命名（`F2`）、复制（`Ctrl+C`）、剪切（`Ctrl+X`）、粘贴（`Ctrl+V`）、新建文件夹（`Ctrl+Shift+N`）、复制完整路径（`Ctrl+Alt+C`）
15. **按百分比连续平滑缩放**：在各视图模式内按百分比连续缩放（行高/图标大小平滑变化），达到阈值再切换视图形态，并支持 `Ctrl+滚轮` 缩放


---

## 第 5 轮（2026-12-08 21:40 & 21:44 记录）— 已落地

1. **分屏拖放靶点交互升级（参考图 1~3）**：窗口外侧常驻 4 个全局侧翼靶点（`split_root` 贯穿整侧分屏），各分屏内部 5 靶点仅在鼠标悬停到该分屏时才显示（`hovered_pane_for_dock`）
2. **侧边栏展开/收起内容防卡顿**：外层 `overflow_hidden` 裁切内固定宽度 `268 * scale` 容器，消除动画过程中文字重排抖动
3. **根目录（此电脑 C/D/E/F 盘）改为双击进入**：单击仅选中盘符高亮，左键双击才进入驱动器
4. **关闭标签页平滑补位动画**：关闭标签页后，后续标签沿 Emphasized 曲线平滑左移补位（`slide_x`）
5. **去掉底栏渐变硬边遮罩（参考图 4）**：移除列表底部裁切间隙，让列表内容直接淡入顶部/底部平滑渐变
6. **目录加载中显示 Material 花瓣加载器**：按 `personal-rust-spec.md` §7 实现 5 形态低瓣数花瓣加载器 `m3_petal_loader`，替换目录/树/右键子菜单/路径浮层加载态
7. **设置页滚轮事件隔离**：设置遮罩与主体添加 `.occlude()` + `capture_scroll_overlay`，彻底阻断滚轮渗透至底层文件列表
8. **路径栏空白区悬停高亮（参考图 5）**：面包屑右侧空白区域悬停时呈现胶囊高亮提示单击编辑
9. **设置页描边置顶不被裁切**：`modal_drawer_shell` 外层裁切容器自带 `border_1().border_color(outline_variant)`，开关动画全程不裁描边
10. **自定义界面背景深度（最暗可达纯黑 100% 黑）**：新增 `surface_depth`（`0..1`）并在「自定义颜色」提供滑条，最暗时最深表面色阶直达 `#000000`
11. **补齐「创建时间」列**：文件列表在「修改日期」旁新增「创建日期」列（`Entry::created`），支持排序与拖动列宽
12. **列头分界线与下方列内容严格对齐（参考图 6）**：统一列头与数据行的水平内边距与 `8px` 分隔槽，确保列头竖线与行内容对齐
13. **右键菜单全面升级（参考图 7）**：支持系统级联子菜单展开（含 `fill_submenu` 懒加载）、过滤与顶部快捷栏重复项、滚轮隔离 + 平滑滚动、M3 垂直滚动条以及随 `font_size` 缩放
14. **侧边栏指示条改为圆点 + 移动速度拉伸（参考图 8）**：选中指示器改为圆形指示点，仅在同组滑动时随速度轻微纵向拉伸，停稳恢复正圆
15. **软件书签自动同步**：支持从 `%APPDATA%\Voidstar\FilePilot\FPilot-UserData.json` 读取 `PathBookmarks`（首次自动导入 + 设置页一键同步按钮）
16. **进入文件夹缩放 + 不透明度过渡动画（可开关）**：切换目录触发缩放 + 不透明度 Emphasized 过渡，设置页可关闭
17. **磁盘悬停提示卡跟随盘符位置（参考图 9）**：悬停侧边栏驱动器时提示卡直接锚定在对应盘符右侧
18. **彻底修复文件列表滚轮平滑滚动**：通过捕获阶段 `capture_scroll_overlay` 拦截 `uniform_list` 原生瞬跳滚轮，实现真正的 Emphasized 平滑滚轮与 `Ctrl+滚轮` 缩放
19. **标签页工作区左上角圆角**：每个 pane 卡片统一 `14px` 圆角（含左上角），与底座清晰分离
20. **文件列表顶部黑色渐变 + 初始行位置隔离**：列表顶部新增 `24px` 由上至下黑色渐变，列表内 `pt(18px)` 使首个文件夹初始不被遮挡
21. **地址目录长圆角胶囊垂直居中**：导航栏高度 `42px`、地址栏 `32px`、面包屑胶囊 `24px` 垂直居中对齐

---

## 第 6 轮（2026-12-08 22:20 记录）— 已落地

1. **修复拖拽标签时各分屏内部 5 靶点不显示**：将 `#pane-box` 的 `.on_hover` 替换为 `.on_drag_move::<DragTabPayload>`，拖放过程中进入任意分屏立即显示该分屏 5 个内部停靠靶点
2. **去掉右键菜单「格式化」**：过滤系统菜单中 `verb == "format"` 或含「格式化」的条目，避免误触
3. **右键二级菜单悬停展开 + Emphasized 动画**：悬停或点击 `Submenu` 时以 `drawer_shell` + `submenu_anim` 沿 Emphasized 曲线平滑展开
4. **右键菜单添加「以管理员身份运行」**：针对文件条目自动提供「以管理员身份运行」入口（调用 `ShellExecuteExW` `runas`）
5. **右键菜单支持系统图标**：转换并缓存 `Thumbnail` 为 GPUI `RenderImage`，在一级和二级菜单左侧统一渲染图标
6. **右键菜单收藏功能**：每条系统菜单项右侧支持点击 `★/☆` 收藏（持久化 `favorite_context_actions`），收藏项自动置顶分组显示
7. **书签显示文件夹/文件图标**：侧边栏书签列表按真实目录/文件显示暖金色文件夹或文件图标
8. **地址目录向上退回保留更深层级路径**：在 `TabState::trail_path` 记录当前分支最深路径，退回上一级或更上一级时保留后续可前进层级，切换不同分支才清除
9. **左侧栏次级项缩进 + 驱动器项 Y 轴居中**：侧边栏分组子项增加 `14px` 左侧缩进，驱动器行启用 `justify_center` 垂直居中
10. **全局采用 Material 推荐字体**：在 `#pilot-root` 设置 `.font_family("Roboto")`（CJK 自动回退系统字体）
11. **分屏独立列宽 + 相邻两列总宽守恒拖动**：列宽状态从全局移至每个 `PaneState` 独立维护，拖动任意列分隔线仅调整相邻两列（不带动左侧或其余列）

---

## 第 7 轮（2026-12-08 22:53 记录）— 已落地

1. **分屏外侧全局靶点按布局去重（图 1）**：按根布局 `LayoutNode` 自动去重（单屏不显示冗余全局翼；水平分屏隐藏左右全局翼仅保留上下；垂直分屏隐藏上下全局翼仅保留左右）
2. **关闭分屏/标签窗格平滑补位动画（图 2~3）**：`close_pane_group` 先将父分屏比例沿 Emphasized 曲线动画收拢至 `0.0 / 1.0`，完成后再移除叶节点，surviving 分屏平滑展开补位
3. **修复右键菜单滚动条拉杆点不到（图 4~5）**：将 `capture_scroll_overlay` 限制在 `#ctx-scroll` 自身内层容器，外层行赋予明确高度，确保 `m3_scrollbar` 独立可点可拖
4. **右键二级菜单精准对齐触发项 + 离开悬停自动收起（图 4~5）**：
   - 用 `canvas` 实测各 `Submenu` 行真实窗口 Y 坐标作为二级菜单展开起点（7-Zip、发送到等均精准对齐）
   - 悬停到非子菜单项或移出主菜单与二级菜单区域时，自动收起二级菜单
5. **中/大/超大图标视图支持真实图片缩略图预览（图 6）**：后台线程异步 `image::open` + `.thumbnail(180, 180)` 解码并缓存为 `RenderImage`，在图标网格中直接预览原图
6. **修复侧边栏选中胶囊越往下越不对齐（图 7~8）**：用 `canvas` 实测各分组内子项真实相对 Y 坐标与高度驱动共享滑动胶囊与圆点，彻底消除长列表累积偏移

## 第八轮反馈（已落地）
1. **自适应路径层级弹窗位置**：双击面包屑任意层级时，用 `canvas` 记录该层级在窗口中的真实坐标，弹窗自适应对齐在对应分栏层级下方（底部空间不足时自动向上弹出，宽度与 X 轴随窗口边界自适应裁剪）
2. **左侧栏右键菜单支持**：最近访问、书签、存储设备（盘符）与常用位置目录均接入右键上下文菜单，支持系统外壳菜单、置顶快捷操作、以管理员身份运行、收藏操作等功能
3. **彻底消除主线程同步磁盘 I/O 与休眠机械硬盘卡死**：
   - 将书签 `is_dir` 检测改为后台线程池异步缓存（`bookmark_is_dir`），移除侧边栏每帧渲染、启动历史目录、地址栏及路径弹窗提交时的主线程 `exists()`/`is_dir()` 调用
   - 进入未加载完成的文件夹/休眠硬盘时立即显示居中 M3 花瓣加载动画（`render_loading_state`），界面全程不卡顿，待 `DirService` 枚举完成后自动呈现目录
4. **顺滑侧边栏展开/收起动画**：像素对齐侧边栏宽度并使用固定宽度内部平移定位，移除分组展开时的冲突纵向位移，消除文字重排与跳动卡顿
5. **移除文件夹进出切换动画**：去掉目录切换时的缩放与淡入过渡及设置页对应开关，切换目录即刻响应

## 第九轮反馈（已落地）
1. **文件树下删除/刷新不折叠文件树**：`TabState::navigate` 与 `InlineTree::refresh_all` 在同目录 `NavKind::Refresh` 时保留已展开节点、展开箭头动画与滚动位置；若已展开的子目录自身被删除则返回 `ListFailed` 时自动清理该节点
2. **添加撤回功能（`Ctrl+Z`）**：在 `keymap.rs` 注册 `Undo`（默认 `ctrl-z`，支持快捷键自定义），维护最多 50 步 `UndoAction` 栈，支持撤回重命名、撤回新建文件夹、从 Windows `$Recycle.Bin` 还原删除项（`restore_from_recycle_bin`）、撤回复制与撤回移动/剪切
3. **新建文件夹立即进入重命名**：`create_folder_in_pane` 创建文件夹后立即在当前列表插入条目、选中并聚焦 `rename_input` 全选名称进入行内重命名（兼容快捷栏、快捷键与右键菜单入口）
4. **重命名点击其他地方自动提交（`Esc` 取消）**：`dismiss_popups_and_blur` 与切换目录时调用 `commit_rename` 提交修改并写入撤回栈；按下 `Esc`（`DismissOverlay` / `InputEvent::Cancel`）仍保持取消重命名

## 第十轮反馈（已落地）
1. **新建标签打开当前目录**：标签栏 `+` 按钮与 `Ctrl+T`（`NewTab`）默认继承当前窗格活动标签页所在目录，而非固定打开「此电脑」
2. **「此电脑」磁盘列表支持点击列头排序**：在 `TabState` 新增 `drive_sort_col` / `drive_sort_asc`，`render_this_pc` 六列（名称、类型、文件系统、可用空间、总容量、占用率）均支持左键点击切换升/降序并显示排序箭头

## 第十一轮反馈（已落地）
1. **蓝色版 Arke Pilot 程序图标**：复用原版 `arke.svg` / `arke-small.svg` 几何与光影结构制作蓝色版 `pilot.svg` / `pilot-small.svg`，通过 `genicon` 生成多尺寸 `pilot.ico`，并通过 `pilot.rc` + `build.rs` 嵌入 `arke-pilot.exe`
2. **零拷贝虚拟列表与文件树扁平缓存**：`InlineTree::cached_flat` 改为 `Rc<Flat>` 共享缓存，移除 `snapshot_rows` 每帧整表 `Vec<Entry>` 克隆，实现滚动与重绘零拷贝切片访问
3. **系统时区缓存 + O(1) 状态栏计数 + 缩略图缓存上限收敛**：`sys::format_modified` 用 `OnceLock` 缓存系统时区；`TabState` 维护 `cached_total_dirs` / `cached_total_files` 使无选中时状态栏计数 O(1)；`thumb_cache` 上限收敛至 256 项防大图目录内存膨胀

## 第十二轮反馈（已落地）
1. **去掉启动控制台窗口**：`crates/pilot/src/main.rs` 改为 `#![cfg_attr(windows, windows_subsystem = "windows")]`，无论开发还是发布版本都不再弹出 CMD/PowerShell 窗口
2. **安装到 `D:\ruanjian\ArkePilot\`**：以 `--profile release-fast`（`opt-level = 3`、剥离调试符号）编译并安装到 `D:\ruanjian\ArkePilot\arke-pilot.exe`，同步附带 `LICENSE`、`README.md` 及快捷方式
3. **Windows 安装程序与多平台开源发布**：
   - 新增 Inno Setup 安装脚本 `installer/arke-pilot.iss`（默认目录 `D:\ruanjian\ArkePilot`，带蓝色图标、桌面与开始菜单快捷方式）
   - 完成 `config.rs` / `keymap.rs` / `sys.rs` / `shell.rs` 的 Linux & macOS 跨平台适配
   - 新增 `.github/workflows/pilot-release.yml`（推送 `pilot-v*` 标签自动发布 Windows 安装包/便携包、macOS arm64/x64 `.app` 与 Linux `x86_64` 包）
   - 新增 `crates/pilot/README.md`，明确采用与原版 Arke 一致的 `AGPL-3.0-only` 开源协议

## 第十三轮反馈（已落地）
1. **右键二级菜单间隙不断触**：为主菜单与二级菜单之间增加无缝悬停桥接热区（`pilot-context-submenu-wrap`，重叠主菜单边缘 `4px` 并覆盖 `6px` 视觉间隙），并添加 `220ms` 离开宽限期（`submenu_close_at`），正常移入二级菜单不再消失
2. **接管系统文件管理器与 Win+E**：复用 `arke_core::folder_handler` 与 `arke_platform::windows::registry::UserRegistry`，在设置页新增「接管系统文件管理器」「同时接管 Win+E」「一键还原 Windows 资源管理器」开关，支持 `--restore-explorer`、`--home`、虚拟文件夹回落 `explorer.exe` 及卸载自动还原

## 第十四轮反馈（已落地）
1. **文件跨软件双向拖放（Windows OLE 拖出 + 外部拖入 + 窗格间拖拽）**：
   - 接入 `arke_platform::windows::fileops::drag_out`（OLE `DoDragDrop`），在 `render_file_drag_out_watch` 监听鼠标拖出窗口或 Alt+Tab 切窗时自动移交系统拖放循环，支持拖向浏览器、聊天软件、编辑器、桌面及资源管理器等第三方软件
   - 在详情/文件树/列表行、图标网格与窗格容器中接入 `DragFilesPayload`（多选批量拖拽、拖入子文件夹、按住 `Ctrl` 复制）与 `gpui::ExternalPaths`（从外部拖入文件复制/按住 `Shift` 移动），并接入 `Ctrl+Z` 撤回栈

- [x] Round 15（详情视图窄窗格列宽自适应比例）：
  - [x] 在 `PaneState` 中通过 `details_width` 测量详情表头实际宽度，并由 `compute_effective_details_cols` 按比例自适应缩放右侧 `类型`/`修改日期`/`创建日期`/`大小` 列，保证 `名称` 列在窄分栏或还原窗口时始终保留可读宽度（不再被压成 0px）
  - [x] `ColResizeDrag` 接入缩放系数 `scale`，窄窗格下拖动列分隔线依然与鼠标 1:1 同步
- [x] Round 16（接管系统文件管理器覆盖 `Directory` / `Drive` 优先级键）：
  - [x] `sync_default_file_manager` 新增 `sync_dir_and_drive_handlers`（覆盖 `HKCU\Software\Classes\Directory\shell\open\command` 与 `Drive\shell\open\command` 及 `DelegateExecute=""`，并用 `pilot-dir-drive-backup.json` 备份还原），同时调用 `SHChangeNotify(SHCNE_ASSOCCHANGED, ...)` 刷新系统外壳关联缓存
  - [x] `PilotShell::new` 在 `default_file_manager = true` 时启动自动同步，升级后立即接管原先被 `FPilot.exe` 占用的 `Directory`/`Drive` 键
- [x] Round 17（工作区管理与关闭自动持久化）：
  - [x] 左上角侧栏图标右侧新增窗口图标 `tb-workspace`，点击按 M3 强调曲线弹出工作区管理面板，支持切换工作区、**新建工作区**、**复制当前**、重命名与删除
  - [x] 在 `PilotConfig` 中持久化 `workspaces`（完整保存分栏树、各窗格标签页路径与缩放/视图状态）及 `active_workspace_id`；`PilotShell::drop` 与分栏/标签/导航变更时自动保存，下次启动自动恢复上次关闭时的最后一个工作区
