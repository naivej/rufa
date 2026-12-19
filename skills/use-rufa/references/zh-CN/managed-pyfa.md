# 受管 Pyfa

仅当玩家需要写入或实时状态时，为选定档案配置受管访问。独立模式即可读取[已提交的存档](pyfa-profiles.md)。实时模式会启动专用桌面，无法接管已打开的普通 Pyfa 窗口。

## 准备档案和备份目录

新配置先用可丢弃的测试档案验证。操作真实存档前核对主机与版本的适用性。请玩家处理待保存内容，关闭使用该档案的普通 Pyfa，并在受管访问期间保持关闭。普通 Pyfa 不会遵守 Rufa 的租约。

档案放在私有本地目录。备份使用档案目录以外、仅所有者可访问的独立目录，实时模式另需一个独立的私有安装目录。父目录须可信，文件应为只有一个硬链接的普通文件，存储应支持锁和原子重命名。若所有权、权限或存储不满足条件，先报告具体问题，不擅自改权限或移动玩家数据。

`saveddata.db` 同级要有可写的 `rufa-profile.lease`。文件缺失时以排他方式新建，写入一个值为 0 的字节。保留现有租约和备份锁。预留最多 8 份写入前备份和 4 份升级前备份的空间，每份最多 128 MiB。备份目录保持在 256 个条目以内，保留恢复所需的备份和回执。

## 离线保存

在[启动参数](setup.md)中数据库路径后追加下列参数，使用绝对路径，再验证实际访问模式。

```text
--offline-profile <档案目录> --offline-backup <备份目录>
```

## 实时桌面

1. 将[同一次构建](setup.md)的可执行文件、原生库和 `launcher.py` 放入私有安装目录，保留原名。注册文件和 MCP 命令必须指向同一份已校验的 `eve.db`。
2. 从启动器的 `PYFA_PIN.commit` 获取提交号，下载 `https://codeload.github.com/pyfa-org/Pyfa/zip/<commit>`。按 `source_zip_sha256` 校验再解压，选择包含 `pyfa.py` 的目录作为源码目录。
3. 在源码目录以外的私有环境安装源码锁定的 `wx-binary` 依赖，使用本机图形会话。依照启动器的 `validate_runtime` 检查解释器、SQLAlchemy、wxPython 版本和 wx 后端。即使环境解释器链接到基础解释器，仍保留环境内路径。运行环境、依赖、源码及父目录经保护并由操作者确认后再登记。
4. 用受保护的可执行文件运行 `inspect-profile-generation <档案目录>`。在程序旁创建 `registration.json`，填入返回的代次、绝对路径和各文件的小写 SHA-256。解释器摘要取实际二进制文件的值。只有操作者完成确认后才能设置 `runtime_authority`。

```json
{
  "version": 1,
  "source": "<Pyfa 源码目录>",
  "game_db": "<eve.db 路径>",
  "profile": "<档案目录>",
  "backup": "<备份目录>",
  "native_sha256": "<原生库摘要>",
  "verifier_sha256": "<Rufa 程序摘要>",
  "launcher_sha256": "<launcher.py 摘要>",
  "python": "<环境中的解释器路径>",
  "python_sha256": "<解释器摘要>",
  "profile_generation": "<档案代次>",
  "runtime_authority": "operator_certified_private_runtime"
}
```

### 可选的桌面设置

省略 `pyfa_language` 会使用保存的界面偏好。覆盖 Pyfa 界面语言不会改动游戏数据语言或已保存的偏好。显示译文还需要从匹配且已校验的 Pyfa 数据包里取出 `app/locale/<locale>/LC_MESSAGES/lang.mo`，放入源码下对应的 `locale/<locale>/LC_MESSAGES/` 目录。单独下载的源码缺少编译好的译文。Rufa 的 `--lang zh-CN` 只控制 Rufa。

省略 `pyfa_logging` 时默认关闭调试，日志级别为 Error，禁止转储。按要求可传 `{"debug":true,"level":"Warning","allow_dump":false}`。调试内容会写入主机标准错误，日志和本地文件中可能有敏感信息。仅在玩家允许触发 Dump All Logs 时开启 `allow_dump`。此项不授权读取日志。

### 启动

实时模式可以在租约保护下先做快照，再把架构 50 升级到 51。迁移前需与玩家确认。对最终注册文件计算小写 SHA-256，在[启动参数](setup.md)中数据库路径后追加

```text
--live-registration <registration.json 的绝对路径> --registration-sha256 <摘要>
```

注册文件每次变更后都要重新计算摘要，在待处理内容已妥善保存后重启受管桌面。

## 核实连接

用 `attach_profile` 打开登记过的目录。确认 `access.mode` 是所需的 `managed_offline` 或 `managed_live`，检查具体能力，报告实际模式和所有问题，再[操作档案](pyfa-profiles.md)。

升级后本次会话使用新的 `access.profile_generation`。下次启动前重新获取代次、更新注册文件并重新计算摘要。协调进程断开时，如果玩家还有待保存的编辑，桌面可能继续持有租约。保留这些编辑。
