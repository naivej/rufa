# Rufa 中文版 · EVE Online 配船助手

[English](README.md) · **简体中文**　｜　[安装指南](skills/use-rufa/references/zh-CN/setup.md) · [配船手册](skills/use-rufa/references/zh-CN/comparing.md) · [中英术语表](skills/use-rufa/references/zh-CN/glossary.md)

Rufa 是一个本地 MCP 服务。把它接入支持 MCP 的 AI 助手，就能用中文查舰船、导入 EFT、改装、比较数据，再把选中的方案导出。游戏数据来自 [Pyfa](https://github.com/pyfa-org/Pyfa)，装配计算使用 [Refine](https://github.com/DarkFenX/refine)。

> 试着问助手「把这套茶隼级装配按全 V 技能算一遍。列出纸面 DPS、CPU 和能量栅格余量，指出被跳过的装备。只在内存里试配。」
>
> 可以直接粘贴[中文 EFT 示例](examples/kestrel-zh-cn.eft)。本地试配只需 Rufa 和匹配的 `eve.db`，无需登录 EVE 或打开 Pyfa。

## 中文版有什么

- **中文工具说明**。用 `--lang zh-CN` 启动后，命令行帮助、MCP 指引、工具标题、工具与字段说明和本地 EVE 授权页面会使用简体中文。常见错误附有中文提示，部分底层诊断保留英文原文。
- **用游戏内中文名查询和配船**。支持检索舰船、装备和技能，查看中文介绍与特性。EFT 和技能文本可混用中英文全名，EFT 支持全角逗号。可导出中文 EFT、技能文本、批量购买（MultiBuy）清单、装配统计和 HTML 报告。译名缺失或重名时，导出优先保证能按原类型重新导入。
- **保留英文兼容性**。省略 `--lang` 或指定 `--lang en` 使用英文。工具名、参数键、枚举、错误码和 ID 保持原样。XML、ESI、EFS 等交换格式沿用原约定。中文模式不会更改 Pyfa 界面或游戏客户端的语言。

本仓库是 [naivej/rufa](https://github.com/naivej/rufa) 的中文分支。上游 v0.1.0 的可执行文件不支持 `--lang`。若已有英文版，可以复用校验通过的数据库，另行构建本仓库的程序。

## 快速开始

### 交给 AI 助手安装

支持 Skills 的客户端可以先安装本仓库的操作指南。

```sh
npx skills add jimzxn/rufa
```

再告诉助手「/use-rufa 请按中文安装指南，从 jimzxn/rufa 构建简体中文版，接入当前 MCP 客户端，调用 describe_environment 验证。先只开本地试配。」

安装 Skill 只会添加操作指南。要看到中文工具说明，MCP 客户端还需要启动本分支编译的程序。

### 已有编译好的中文版

将对应系统的程序包解压到独立目录，运行 `rufa --lang zh-CN --help` 检查中文帮助。Windows 用户可在该目录的 PowerShell 里运行 `./rufa.exe --lang zh-CN --help`。程序包不包含游戏数据库。已有匹配的 `eve.db` 时可直接[连接客户端](#连接-mcp-客户端)，否则先按下文从同版本源码提取数据库。

### 手动构建

准备 Git、[rustup](https://rustup.rs/) 和本机的 C/C++ 构建工具。仓库用 `rust-toolchain.toml` 指定 Rust 版本。在 Windows 上使用 MSVC 工具链和 Windows SDK。自动提取游戏数据库另需 Python 3.11 或更高版本和 `curl`。

```sh
git clone https://github.com/jimzxn/rufa.git
cd rufa
cargo build --release --locked --bin rufa
```

可执行文件位于 `target/release/rufa`，Windows 下为 `rufa.exe`。用 `./target/release/rufa --lang zh-CN --help` 检查是否能显示中文用法。

当前版本使用 Pyfa **v2.71.0** 的 `eve.db`。若没有与 [PYFA_PIN](pyfa_adapter/launcher.py) 中 `db_sha256` 匹配的数据库，在仓库根目录运行下列命令。脚本会下载指定版本的 Pyfa 压缩包、校验 SHA-256、提取 `app/eve.db`，再校验数据库。已有不同版本时请另建空目录。

```sh
mkdir target/pyfa-cache
python tools/pyfa_db.py target/pyfa-cache
```

如果系统的 Python 3 命令叫 `python3`，请相应替换。将程序和脚本打印路径中的 `eve.db` 复制到自己保存程序的目录，避免清理 `target` 时误删。

### 连接 MCP 客户端

以 Windows 本地 stdio 为例，将两个路径替换成你的绝对路径，合并到客户端已有配置。`--lang zh-CN` 放在 `mcp` 前。

```json
{
  "mcpServers": {
    "rufa": {
      "command": "C:/Tools/Rufa/rufa.exe",
      "args": ["--lang", "zh-CN", "mcp", "--eve-db", "C:/Tools/Rufa/eve.db"]
    }
  }
}
```

若客户端采用 Codex 的 TOML 配置，可用下面的写法。两种格式选一种即可。

```toml
[mcp_servers.rufa]
command = "C:/Tools/Rufa/rufa.exe"
args = ["--lang", "zh-CN", "mcp", "--eve-db", "C:/Tools/Rufa/eve.db"]
```

重新连接后让助手调用 `describe_environment`，确认有 `local_fitting`，并核对 `implementation.pyfa` 的数据库版本和摘要。正常的 stdio 服务会等待客户端发来请求，单独双击程序不会打开配船窗口。

## 试一次中文配船

1. 调用 `browse_catalog`，参数为 `{"view":"ships","text":"茶隼"}`，应找到茶隼级（`type_id=602`）。用 `inspect_catalog_item` 查询 `{"name":"茶隼级","include_traits":true}`，英文标准名在 `name`，中文名在 `localized_names.zh`。
2. 把[示例](examples/kestrel-zh-cn.eft)的整段文本放入 `derive_fit` 的 `inputs` 数组，设置 `operation="import"`。检查每项的 `outcome` 和警告，记下返回的 `workspace` 与 `revision.id`。
3. 在同一工作区用 `evaluate_fits`，传入 `revisions` 数组和 `pilots=["all_5"]`。在本版数据和默认设置下，该示例的纸面 DPS 约为 **54.22**。目标速度、距离、抗性等会改变实际伤害。
4. 用 `export_fit` 导出 `eft` 或 `multi_buy`。需要复核时重新导入 EFT，核对舰船和槽位。完成后调用 `release_workspace`。

| 想调整的内容 | 使用的选项 |
| --- | --- |
| Rufa 服务语言 | 启动参数 `--lang zh-CN` 或 `--lang en` |
| 使用中文或英文物品名检索 | 在支持该字段的工具中传 `game_data_language="zh"` 或 `"en"` |
| 模拟 Pyfa 的界面语言 | `browse_ship_groups` 的 `ui_locale="zh_CN"`，只影响界面标签 |
| 中文名称对应多个物品 | 按 `type_id` 核对，EFT 中改用英文全名 |

## 更多功能和使用范围

- [对比装配](skills/use-rufa/references/zh-CN/comparing.md)支持内存分支、技能差异、射程与时间图、舰队投射、估价和采购。每项能力都有适用范围，先查 `describe_environment`。能搜到的装备未必能计算，能导入的方案也未必能保存。
- [Pyfa 档案](skills/use-rufa/references/zh-CN/pyfa-profiles.md)可以读取已保存装配。若要写入、恢复或查看正在编辑的标签页，请按[受管 Pyfa](skills/use-rufa/references/zh-CN/managed-pyfa.md)单独配置。
- [EVE 账号与 ESI](skills/use-rufa/references/zh-CN/esi.md)可按授权读取技能和游戏内装配。发送或删除装配前须预览并取得玩家确认。在线报价和公开物品查询也会联网。基础试配不需要这些功能。

装配建议取决于技能、预算、交战条件和当前支持范围。上船前请在游戏中核对。

## 许可

Rufa 使用 [AGPL-3.0-or-later](LICENSE)，保留 [Refine 的版权声明](https://github.com/naivej/refine/blob/789dd1ce5e889468453f4ab3631f1152ef70a7fe/LICENSE)。受管 [Pyfa](https://github.com/pyfa-org/Pyfa/blob/3cc02d7950dae3059b32614212d889277d332d65/LICENSE) 单独采用 GPL-3.0-or-later。上游发布包及其对应源码见[上游 Releases](https://github.com/naivej/rufa/releases)。本分支的中文改动见[本仓库源码](https://github.com/jimzxn/rufa)。
