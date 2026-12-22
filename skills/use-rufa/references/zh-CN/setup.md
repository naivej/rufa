# 在本机安装 Rufa 中文版

## 检查当前连接

先检查当前 MCP 客户端的 Rufa 工具和对应配置。已连通时先按下文验证，名称不同也可以复用。已有英文版也可以用中文讲解结果。如果目标是中文工具说明或中文 EFT 导入，需要支持 `--lang zh-CN` 的版本。排障时先核对程序路径、版本、数据库校验值和启动错误。

新建连接采用本机 stdio，选择能满足需求的最小私有范围。临时试用优先选择会话配置，长期使用可选私有工作区。若客户端只有共享或全局配置，先说明影响范围并取得同意。保留其他连接、工作版本、文件权限、系统软件包、PATH、终端启动项和后台服务。安装文件放在当前用户可写、独立于版本控制和同步目录的私有位置。

基础试配只需要程序和 `eve.db`，不用连接玩家档案、桌面或 EVE 账号。

## 获取中文程序

1. 检查已有可执行文件的 `--version` 和 `--lang zh-CN --help`。只有版本号相同不足以证明支持中文。Rufa v0.1.0 发布包没有此选项。
2. 从 [naivej/rufa](https://github.com/naivej/rufa) 的源码构建。需要 Git、rustup 和当前平台的原生编译工具。Windows 使用 MSVC 与 Windows SDK。记录所用的提交号，保留仓库中的 `rust-toolchain.toml` 和 `Cargo.lock`。
3. 在全新目录执行下面的命令。已有源码时先确认来源和本地修改，不覆盖工作区。

```sh
git clone https://github.com/naivej/rufa.git
cd rufa
git rev-parse HEAD
cargo build --release --locked --bin rufa
./target/release/rufa --lang zh-CN --help
```

复制 `target/release/rufa` 到安装目录，Windows 下使用 `rufa.exe`。仅[桌面协作](managed-pyfa.md)需要同一次构建的原生库和 `pyfa_adapter/launcher.py`。构建原生库的命令为

```sh
cargo rustc --release --locked --features mcp-preview --lib --crate-type cdylib
```

若玩家指定使用发布包，从该版本的发布页取得与服务端主机匹配的程序包和 `SHA256SUMS`。先核对文件名与 SHA-256 再解压到新目录，确认版本和中文选项。摘要缺失、校验失败或该包不支持中文时说明情况，保留现有安装。英文安装步骤见[英文安装指南](../setup.md)。

## 准备游戏数据库

在同一份源码的 `pyfa_adapter/launcher.py` 里以文本方式读取 `PYFA_PIN` 的 JSON。只有本地 `eve.db` 的 SHA-256 与 `db_sha256` 完全相同时才复用。检查失败时保留原文件，另建空目录。可在仓库根目录用 Python 3.11+ 和 curl 执行

```sh
mkdir target/pyfa-cache
python tools/pyfa_db.py target/pyfa-cache
```

脚本从 `https://github.com/pyfa-org/Pyfa/releases/download/<release>/pyfa-<release>-win.zip` 获取游戏数据。所有主机均使用这个压缩包，`<release>` 含前导 v。脚本按 `windows_zip_sha256` 校验压缩包，提取 `app/eve.db`，再按 `db_sha256` 校验数据库。校验不符立即停止。将确认过的数据库放到安装目录。

## 连接客户端

用可执行文件的绝对路径作为命令，通常命名为 `rufa`。以下五个参数要按顺序分别传递，最后一个参数替换成数据库的绝对路径。

```json
["--lang", "zh-CN", "mcp", "--eve-db", "C:/Tools/Rufa/eve.db"]
```

仅当玩家提出相应需求时，才按顺序追加选项。

1. 写入或桌面协作选[受管 Pyfa](managed-pyfa.md)中的一种模式。读取[已提交的存档](pyfa-profiles.md)不需要额外启动参数。
2. 接入账号时追加 [ESI 注册](esi.md)参数。

优先只重载这一条连接。重启会使内存工作区失效，先保留待处理内容。基础验证跳过会访问外部网络的市场报价和公开物品查询。

## 验证并报告

通过玩家要使用的 MCP 客户端调用 `describe_environment`，参数为 `{}`。确认返回 `local_fitting`，`implementation.rufa_version` 与可执行文件一致，`implementation.pyfa.pyfa_release` 和 `implementation.pyfa.eve_db_sha256` 与数据库一致。查看工具列表中的中文说明，再用 `browse_catalog` 搜索 `{"view":"ships","text":"茶隼"}`，核对 `type_id=602`。客户端可能只显示原始工具名，先查看描述再判断语言。

报告客户端、连接名、传输方式、配置位置、作用范围和持久性。列出程序路径、启动参数、版本、数据库路径和版本，说明哪些配置是复用的、哪些有改动。按只读状态或连接结果单独核验可选集成，省略密钥、授权令牌和登录链接。

若必须重开客户端会话，注明客户端验证待完成和重连后的检查命令。直接运行程序只能证明程序可以启动。说明回退方法，保留原配置时可切回原连接；只想切换到英文时去掉前两个参数并重连。
