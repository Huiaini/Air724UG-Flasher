# 合宙 8910 模块一键刷机

[![Rust](https://img.shields.io/badge/Rust-1.75%2B-orange?logo=rust)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-blue?logo=windows)]()
[![License](https://img.shields.io/badge/License-MIT-green)](LICENSE)

面向 **合宙（Luat）展锐 8910 平台系列模组**（Air724UG、Air720UG / Air720UH、Air722UG、Air820UG、Air795UG 等）的 Windows 桌面工具：一键刷机、AT 实时终端、LuatOS 脚本日志、USB 驱动安装、设备信息读取、自动更新，单文件 exe 即开即用。

> ⚠️ **本仓库和发布的程序均不包含任何固件（.pac）**，刷机前请自行准备与模组型号匹配的固件并在界面里手动选择。

---

## 模块支持

本工具为 **展锐 8910 系列通用版**，不再限定 Air724UG 单一型号：启动时会弹出「模块支持说明」，顶栏「支持模块」按钮可随时再次查看。

### 支持的模组（展锐 8910 平台）

| 型号 | 说明 | 专属 AT 命令要点 |
| --- | --- | --- |
| Air724UG | 经典 Cat.1 模组（展锐 UIS8910DM，24×24 mm，4G 单模） | VoLTE（`AT+SETVOLTE` / `AT+CIREG`）、`AT+CTEC`、工程模式 `AT+EEMGINFO?` |
| Air720UG | Cat.1，兼容 Cat.4 经典封装（4G 单模） | VoLTE、`AT+SIMCROSS`、`AT*SECUREBOOT`、`AT+CTEC` |
| Air720UH | Cat.1，兼容 Cat.4 经典封装（4G + 2G 双模） | `AT+CREG?` / `AT+CGREG?`、`AT^SYSCONFIG`、`AT^SYSINFO` |
| Air722UG | 小尺寸 LGA 封装 Cat.1（国内全网通） | VoLTE、`AT+CTEC`、`AT+CADC`、`AT+CNETLIGHT` |
| Air820UG | Cat.1 + GNSS 定位二合一 | `AT+CGNSPWR` / `AT+CGNSINF` / `AT+CGNSTST` / `AT+CGNSVER` |
| Air795UG | 全球通 4G + 2G（展锐 8910） | `AT+CREG?` / `AT+CGREG?`、`AT^SYSCONFIG`、`AT^SYSINFO` |

支持条件：模组为展锐 8910 平台、运行 LuatOS / 合宙 AT 固件；AT 口发送 `AT*DOWNLOAD=1` 后能进入下载模式（设备管理器出现 `SPRD U2S Diag` 下载口）；使用与模组型号匹配的 `.pac` 固件。

**机型认证与专属命令**：连接后软件自动发送官方 `AT+CGMM`（查询模块型号）与 `AT^HVER`（查询平台硬件版本）完成机型认证，概览卡直接显示认证型号（如 `Air724UG`），支持说明与快捷指令弹窗显示「已认证：型号」；快捷指令按认证机型**自动切换**为该型号专属命令（每型号 24 条，依据官方《上海合宙 Cat.1 模组(展锐 8910 平台系列) AT 命令手册 V1.1.4》整理），未连接时可点击型号标签预览各型号专属命令。

### 暂不支持的平台

| 平台 | 代表型号 |
| --- | --- |
| 移芯 EC618 | Air780E / Air780EG / Air700E / Air600E 等 |
| 展锐 8850 | Air780EM / Air780UA / Air780UU 等 |
| 其他平台 / MCU / GNSS | Air8000、Air1601、Air105、Air32、Air530 等 |

---

## 界面截图

以下均为程序实际运行窗口截图（演示模式 `--demo` 提供模拟 AT 数据，界面布局与连接真实模组时一致）。

![主界面：AT 实时终端 + 刷机面板](docs/screenshots/01-main.png)

| 模块支持说明 | 首次启动：选择运行方式 |
| :---: | :---: |
| ![模块支持说明](docs/screenshots/06-support.png)<br>**模块支持说明** | ![首次启动：选择运行方式](docs/screenshots/02-first-run.png)<br>**首次启动：选择运行方式** |
| ![设置与更新（安装版）](docs/screenshots/03-settings.png)<br>**设置与更新（安装版）** | ![选择安装磁盘](docs/screenshots/04-install-drive.png)<br>**选择安装磁盘** |

---

## 功能特性

### 刷机
- 固件**手动加载**：点「选择固件…」选取任意位置的 `.pac`（会记住路径），或把 `.pac` 放入固件目录自动识别（多个时取最新修改的一个，文件名显示在固件栏）
- 一键刷机：自动完成进入下载模式、调用下载器、进度与日志实时显示、暂停/继续、批量刷机；连接后概览卡直接显示检测到的模组型号
- 读开机信息：读取 IMEI / ICCID / SN / 固件版本等；读取期间自动暂停刷机，结束后恢复
- 刷机日志写入 `logs/flash_*.log`（开头记录工具版本与适用平台）

### AT 实时终端
- SecureCRT 风格深色终端，自动轮询并完整显示收发数据流（指令、回显、状态行、URC）
- 快捷指令面板：按机型认证结果自动切换当前型号专属 AT 命令（Air724UG / Air720UG / Air720UH / Air722UG / Air820UG / Air795UG 各 24 条，依据官方 AT 命令手册 V1.1.4 整理），三列显示（命令 + 说明），悬停查看官方说明、返回示例与提示，点击复制；未连接可点型号标签预览
- 状态栏设备概览：SIM 卡、信号 CSQ、网络注册、运营商、供电电压与射频温度（彩色粗体文字，电压偏低/温度过高自动变色；状态每 10 秒、电压温度每 20 秒刷新，详情每 60 秒刷新），悬停显示详情（ICCID / IMSI / 手机号、RSRP / RSRQ、TAC / 小区 ID、完整 IPv4 / IPv6 与 DNS、接入技术、电压 mV / 电量 / 充电状态等）
- LuatOS 脚本日志：自动打开模块的 `user_log` 口（921600 8N1），`log.info / log.warn / log.error` 等输出以「LOG ←」前缀实时显示，按级别着色，不污染 AT 状态解析
- 支持暂停缓存、清屏、复制全部、保存日志；AT 日志自动落盘 `logs/at_*.log`
- 演示模式（`--demo`）：无设备也能预览界面与数据流

### USB 驱动安装
- 内置 Windows 10/11（微软 WHQL 签名）与 Windows 7/8/8.1（官方签名）两套驱动，无需关闭驱动签名
- 自动识别系统版本选择驱动包，一键调用 DPInst 安装；安装前检查管理员权限并给出提示
- 驱动只在点击安装时按需释放到临时目录，退出即清理

### 安装 / 便携 / 卸载
- **首次启动**让用户选择运行方式：
  - **安装到磁盘**：可任选本机固定磁盘（自动枚举并显示可用空间，系统盘无管理员权限时标注不可写），安装到 `<所选盘>:\Luat8910`，自动创建桌面快捷方式
  - **绿化便携运行**：单文件、不安装、不写 exe 所在目录、不建快捷方式
- **绿化便携版**的 `settings.json`、`firmware`、`logs` 以及解压出的下载器/驱动全部放在 `%TEMP%\Luat8910-<版本>-<pid>`，退出时整体清理（被占用时由后台清理助手兜底删除）；选择记录在 `%LOCALAPPDATA%\Luat8910\portable.flag`
- **安装版**数据保存在安装目录（`settings.json`、`firmware`、`logs`），更新时原地替换主程序；从旧版升级时，旧安装目录 `X:\Air724UG` 会自动整体迁移为 `X:\Luat8910`（固件、日志、设置一并保留，主程序统一改名为 `合宙8910模块一键刷机.exe`），桌面旧快捷方式「Air724UG 一键刷机」自动清理并重建为「合宙 8910 模块一键刷机」
- **卸载**：设置 → 关于与更新 → 「卸载…」，删除整个安装目录（含固件、日志、设置）与桌面快捷方式
- **单实例运行**：同一时间只允许运行一个窗口（无论从安装版、便携版还是桌面快捷方式启动），重复打开会提示并自动切换到已运行的窗口，避免多个窗口抢占串口 / 下载口

### 更新
- **默认直接对接 GitHub Releases**：更新源留空时自动查询本仓库 `Huiaini/Air724UG-Flasher` 的 Releases（稳定版只取正式版，测试版包含预发布版），程序启动时自动检查一次，有新版本时顶栏版本徽标变为琥珀色 `v当前 → v最新`，点击即可打开「设置 → 关于与更新」
- 自动匹配 Release 中的 `Luat8910-Flasher-v<版本>.exe` 资产（兼容旧资产名 `Air724UG-Flasher-v<版本>.exe`）并展示更新说明；下载后校验 PE 头与 SHA-256（优先使用 GitHub 资产 `digest`，缺失时读取 Release 里的 `SHA256SUMS.txt`），通过后由新版本自身作为替换器等待旧进程退出 → 替换主程序 → 重启
- GitHub API 未登录请求限 60 次/小时，受限或异常时自动回退到仓库的 Releases Atom 订阅源（普通网页接口，不受 API 限额影响），下载地址按 `releases/download/<tag>/Luat8910-Flasher-v<版本>.exe` 约定拼接
- 仍支持自定义更新源：设置里「更新源」可填 `github:owner/repo`、`https://github.com/owner/repo`、自定义 `manifest.json` 的 `http(s)://` 地址或本地路径；程序目录 `update\manifest.json` 存在时优先使用（兼容离线/自建更新源）

### 界面
- 无边框深蓝顶栏、自绘窗口控制按钮、卡片式布局
- 字体缩放 85% / 100% / 110% / 120%，窗口大小与位置记忆，最小窗口自适应屏幕

---

## 下载

前往本仓库的 **Releases** 页面下载最新版本 `Luat8910-Flasher-v<版本>.exe`（下载后可重命名为 `合宙8910模块一键刷机.exe` 使用，程序功能不受文件名影响；Release 同时附带旧资产名 `Air724UG-Flasher-v<版本>.exe`，供仍在旧版自动更新链路上的用户平滑升级）。

程序内置 GitHub 更新：旧版本可直接在「设置 → 关于与更新」点「检查更新 / 下载更新 / 立即更新并重启」升级到本仓库的最新 Release，无需手动下载。

仓库附带 GitHub Actions 自动构建模板 `ci/release.yml`：将其复制为 `.github/workflows/release.yml`（在 GitHub 网页端新建同名文件即可），之后推送 `v*` 标签（如 `v1.4.0`）就会自动编译并创建 Release。

---

## 快速上手

1. **准备固件**：自行获取适用于你的模组型号（展锐 8910 平台）的 `.pac` 固件（本仓库不提供）。
2. **启动程序**：首次启动会展示「模块支持说明」，确认支持的型号后选择「安装到磁盘」（选盘后安装并建桌面快捷方式）或「绿化便携运行」。
3. **加载固件**：点「选择固件…」选中 `.pac`；或把 `.pac` 放进固件目录（安装版 `<安装目录>\firmware`，便携版为临时目录下的 `firmware`）。
4. **装驱动**（可选）：模组未被识别时点「安装驱动」，按提示以管理员身份安装。
5. **开始刷机**：选择刷机模式，点「开始刷机」。进度与日志实时显示，完成后模组自动重启。
6. **AT 调试**：在 AT 终端选择串口连接，即可看到实时数据流、状态栏概览与脚本日志。

> 刷机有风险，请确保供电稳定、固件与模组型号匹配；因使用本工具造成的任何损失由使用者自行承担。

### 命令行参数

| 参数 | 说明 |
| --- | --- |
| `--version` | 打印版本号与作者后退出 |
| `--portable` | 强制以绿化便携模式运行（跳过首次启动选择） |
| `--install [目录]` | 安装到指定目录（缺省为默认磁盘的 `Luat8910`）并创建桌面快捷方式 |
| `--headless --pac <文件> [--count N]` | 无界面批量刷机（默认 1 台） |
| `--demo` | 演示模式，无设备时预览界面 |
| `--check-update [--channel stable\|beta] [--source <更新源>]` | 命令行检查更新（默认对接 GitHub Releases，发现新版本时打印下载地址、SHA-256 与更新说明） |
| `--apply-update …` | 内部使用：更新替换器 |
| `--rename-exe …` | 内部使用：旧版升级后主程序改名助手 |
| `--migrate-install …` | 内部使用：旧安装目录 `X:\Air724UG` → `X:\Luat8910` 迁移助手 |
| `--cleanup-dir <目录> [毫秒]` | 内部使用：后台清理助手 |
| `--uninstall-apply <目录> <pid> [副本路径]` | 内部使用：卸载助手 |

### 更新清单格式

**默认无需任何配置**：更新源留空且程序目录没有 `update\manifest.json` 时，直接查询 GitHub 仓库 `Huiaini/Air724UG-Flasher` 的 Releases（稳定版取正式版、测试版含预发布版），下载对应标签的 `Luat8910-Flasher-v<版本>.exe` 并校验 GitHub 资产 `digest` 或同标签下的 `SHA256SUMS.txt`；「更新源」也可填 `github:owner/repo` 或 `https://github.com/owner/repo` 指向其他仓库。

如需自建更新源，可使用 `update\manifest.json`（或自定义 URL / 本地路径）：

```json
{
  "stable": { "version": "1.4.0", "url": "Luat8910-Flasher-v1.4.0.exe", "sha256": "…", "notes": "更新说明" },
  "beta":   { "version": "1.5.0-beta.1", "url": "https://…/Luat8910-Flasher-v1.5.0-beta.1.exe", "sha256": "…", "notes": "…" }
}
```

`url` 为相对路径时相对于清单文件所在位置解析；也兼容顶层直接写 `version / url / sha256 / notes` 的单通道写法。

---

## 从源码构建

环境要求：

- Windows 10/11（x64）
- Rust 稳定版（MSVC 工具链，`rustup default stable-msvc`）
- 可选：`windres`（MinGW binutils）用于嵌入图标与版本资源。放在 `PATH` 或 `%USERPROFILE%\.rust-tools\mingw\bin\windres.exe`；没有也能构建，只是 exe 没有图标/版本信息

```powershell
git clone <本仓库地址>
cd <仓库目录>
cargo build --release
# 产物：target\release\luat8910-flasher.exe
```

`build.rs` 会把 `assets/` 下的下载器、驱动、图标压缩内嵌进 exe；**`assets/fw` 目录（若存在）会被强制跳过，固件永远不会被打进 exe**。

### 目录结构

```
.
├── assets/                 # 构建时内嵌的资源
│   ├── driver/Win10/       # Win10/11 驱动（WHQL 签名）
│   ├── driver/Win7/        # Win7/8/8.1 驱动
│   ├── sprdflash.exe       # 展锐下载器
│   └── icon.ico            # 程序图标
├── docs/screenshots/       # 实际运行窗口截图（README 展示）
├── src/
│   ├── main.rs             # 入口与命令行模式（刷机/安装/卸载/清理助手/改名助手）
│   ├── app.rs              # 主界面、设置、首次启动选择、安装/卸载对话框
│   ├── flash_panel.rs      # 刷机面板
│   ├── engine.rs           # 刷机引擎（调用 sprdflash、读开机信息、驱动安装）
│   ├── at_engine.rs        # AT 串口引擎（AT 口 + user_log 口）
│   ├── at_panel.rs         # AT 实时终端与状态解析
│   ├── firmware.rs         # 固件查找与固件目录说明
│   ├── settings.rs         # 设置读写与数据目录（安装版/便携版）
│   ├── update.rs           # 更新通道（GitHub Releases / manifest）、安装到任意磁盘、卸载
│   ├── assets.rs           # 内嵌资源按需解包与退出清理
│   ├── ports.rs            # 串口枚举与设备识别（合宙 8910 系列）
│   ├── dialogs.rs          # 通用弹窗（含模块支持说明）
│   ├── borderless.rs       # 无边框窗口处理
│   ├── theme.rs            # 主题与控件
│   └── meta.rs             # 标题、版本、作者、支持型号、更新日志
├── build.rs                # 内嵌资源压缩生成 + 图标/版本资源
├── Cargo.toml / Cargo.lock
├── CHANGELOG.md
├── LICENSE
└── ci/release.yml          # GitHub Actions 发布工作流模板（复制到 .github/workflows/ 后启用）
```

---

## 固件与第三方组件声明

- **本仓库不包含任何固件文件**（`.pac` 等），`.gitignore` 已排除 `*.pac`、`fw/`、`firmware/`；构建脚本也会强制跳过 `assets/fw`。
- `assets/` 中的 USB 驱动（`driver/Win10`、`driver/Win7`）与下载器 `sprdflash.exe` 来自展锐 / 合宙官方驱动与工具包，**版权归原厂商所有**，在此仅用于驱动安装与刷机调用；如相关权利人有异议，请联系删除。
- 本项目与合宙、展锐官方无关，为个人开源作品。

## 许可证

[MIT](LICENSE) © 2026 晓白.JoCry
