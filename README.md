> **自用 Vibe Coding 项目，请勿传播**

<p align="center">
  <img src="assets/logo.png" width="112" alt="Suki Clash 图标" />
</p>

<h1 align="center">Suki Clash</h1>

<p align="center">基于 Rust、GPUI Kit 和 Mihomo 的桌面代理客户端</p>

<p align="center">
  <a href="https://github.com/shenyefan/suki-clash/releases">下载</a> ·
  <a href="docs/README.md">项目文档</a> ·
  <a href="#开源致谢">开源致谢</a>
</p>

## 简介

Suki Clash 使用 GPUI Kit 的 GPUI Fast 后端构建原生桌面界面，以 Mihomo 为代理内核，提供订阅管理、代理切换、连接查看、流量统计和配置管理等功能。

项目面向 Windows、macOS 和 Linux 开发。不同平台的系统代理、TUN、服务和权限能力存在差异，实际验证范围见[平台生命周期记录](docs/reviews/platform/lifecycle.md)。

## 主要功能

- **订阅管理**：远程与本地订阅、更新、编辑、排序、激活，以及节点 URI 导入。
- **代理管理**：代理组与节点切换、延迟测试、Provider 管理和链式代理。
- **配置管理**：YAML 与 JavaScript 覆写、订阅增强、全局 DNS、嗅探和内核设置。
- **运行信息**：实时流量、流量历史、连接详情、规则查看，以及内核和程序日志。
- **网络集成**：系统代理、代理守卫、TUN 和平台服务管理。
- **桌面功能**：深浅主题、托盘、开机自启、内核与资源数据库更新。
- **备份与维护**：本地备份、GitHub Gist 备份、可选 Age PQ 加密、诊断导出和应用更新。

具体执行边界、已知限制和待验收项见[功能对照与差距清单](docs/reference/cv/cv-gap-checklist.md)。

## 下载与使用

在 [GitHub Releases](https://github.com/shenyefan/suki-clash/releases) 选择系统和架构。首次安装只需下载下表中的一个文件。文件名前缀为 `SukiClash-版本号-渠道`。

| 平台 | 渠道 | 首次安装 |
| --- | --- | --- |
| Windows x64 | `win-x64` | 运行 `-Setup.exe`，或将 `-Portable.zip` 完整解压到可写目录 |
| Windows ARM64 | `win-arm64` | 同上，选择 ARM64 包 |
| macOS Apple Silicon | `osx-arm64` | 打开 `.dmg`，将 Suki Clash.app 拖到“应用程序”后启动 |
| Linux x64 | `linux-x64` | 为 `.AppImage` 添加执行权限后启动 |

`Update`、`Service` 和 `releases.*.json` 供应用更新使用。发布页的 `SHA256SUMS` 可用于核对下载文件。当前发布包未提供发布者签名或 Apple 公证。

正式包附带 Mihomo 和 Geo 数据。导入订阅或本地配置，选择并激活配置，再按需开启系统代理或 TUN。Windows 安装版随安装程序维护系统服务。免安装版的用户配置仍在系统应用目录，系统服务由虚拟网卡页管理。

### 加密与备份

- 订阅默认不加密。加密订阅按提供方要求选择 Age X25519 或 Age PQ，再填写对应私钥。已保存的加密订阅如果没有记录加密方式，需要在“编辑信息”里选择。
- 本地和 Gist 的加密备份仅接受 Age PQ。升级前请保留旧版程序和原私钥，旧 X25519 加密备份无法直接用新版恢复。备份不包含系统凭据库，私钥需单独保管。

## 开发与打包

使用 [仓库指定的 Rust stable 工具链](rust-toolchain.toml)。Windows 使用 MSVC，macOS 需要 Xcode 命令行工具，Linux 的原生库见[工作流](.github/workflows/release.yml)的 `Install Linux native dependencies` 步骤。

在仓库根目录运行开发检查和主程序。

```sh
cargo fmt --all -- --check
cargo clippy --locked --tests
cargo test --locked
cargo run --locked --bin suki-clash
```

开发运行不会自动下载正式包的离线资源。生成可分发安装包需要同时编译主程序和平台服务，准备离线资源，再依次执行 `stage.py`、`pack.py`。详见[本地打包步骤](docs/build/distribution.md#本地打包)。

在 GitHub Actions 中选择 **Build desktop packages** 并从分支手动运行，可下载四个渠道的构建产物。推送与主程序版本匹配的 `vX.Y.Z` 标签后，工作流还会创建或更新 Release 草稿。公开发布需另行确认。

## 文档

| 内容 | 入口 |
| --- | --- |
| 全部文档 | [文档索引](docs/README.md) |
| 设置与数据存储 | [设置存储](docs/features/settings/settings.md) |
| 订阅管理 | [订阅](docs/features/profiles/profiles.md) |
| 配置合成与覆写 | [规则、覆写、DNS 与嗅探](docs/features/configuration/flow.md) |
| 分发与更新 | [桌面打包、分发与更新](docs/build/distribution.md) |
| 开发约定 | [AGENTS.md](AGENTS.md)、[DESIGN.md](DESIGN.md) |

## 开源致谢

感谢以下开源项目及其贡献者。Suki Clash 使用了这些项目的框架、内核、组件、资源或实现参考：

| 项目 | 用途 |
| --- | --- |
| [Rust](https://github.com/rust-lang/rust) | 主程序与平台服务的开发语言和工具链 |
| [GPUI Kit](https://github.com/longbridge/gpui-kit) | 桌面应用框架与组件整合 |
| [GPUI / Zed](https://github.com/zed-industries/zed) | 原生界面与渲染基础 |
| [GPUI Component](https://github.com/longbridge/gpui-component) | 界面组件 |
| [Mihomo](https://github.com/MetaCubeX/mihomo) | 代理内核 |
| [Clash Verge Rev](https://github.com/clash-verge-rev/clash-verge-rev) | 功能与行为参考，部分运行资源处理实现来源 |
| [clash-verge-service-ipc](https://github.com/clash-verge-rev/clash-verge-service-ipc) | 平台服务的上游实现 |
| [sysproxy](https://github.com/zzzgydi/sysproxy-rs) | 系统代理相关实现来源，保留 [MIT 许可](licenses/sysproxy-MIT.txt) |
| [meta-rules-dat](https://github.com/MetaCubeX/meta-rules-dat) | Geo 数据资源 |
| [Twemoji Mozilla](https://github.com/mozilla/twemoji-colr)、[Twemoji](https://github.com/twitter/twemoji) | 旗帜字体与图形，见[字体说明及署名](assets/fonts/README.md) |
| [Lucide](https://github.com/lucide-icons/lucide) | GPUI Kit 组件使用的图标资源 |
| [QuickJS](https://github.com/bellard/quickjs)、[rquickjs](https://github.com/DelSkayn/rquickjs) | JavaScript 覆写执行 |
| [Tree-sitter](https://github.com/tree-sitter/tree-sitter) | 编辑器语法解析与高亮 |
| [Inno Setup](https://jrsoftware.org/isinfo.php)、[self_update](https://crates.io/crates/self_update) | Windows 安装程序与应用更新 |
| [linuxdeploy](https://github.com/linuxdeploy/linuxdeploy)、[AppImage](https://github.com/AppImage/AppImageKit) | Linux 应用打包 |
| [FontTools](https://github.com/fonttools/fonttools) | 旗帜字体裁剪与处理 |

主程序及平台服务使用的 Rust 库，包括直接依赖、间接依赖、构建依赖、测试依赖和平台依赖，完整列于[第三方依赖清单](THIRD_PARTY.md)。版本与来源分别以根目录 [Cargo.lock](Cargo.lock) 和服务的 [Cargo.lock](platform-service/Cargo.lock) 为准。

随包 Geo 数据还包含 MaxMind 提供的 GeoLite2 数据，相关来源见[运行资源说明](packaging/runtime-sources.txt)。服务与相关改编代码的 GPL-3.0 许可见 [platform-service/LICENSE](platform-service/LICENSE)，字体的 Apache-2.0 与 CC BY 4.0 声明见 [Twemoji-LICENSE.md](assets/fonts/Twemoji-LICENSE.md)。各第三方项目的代码、图形和数据遵循其各自许可。
