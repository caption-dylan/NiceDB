# CLI 验证记录

环境：2026-11-27，macOS Apple Silicon（arm64），Rust 1.98.0。

## 已通过

- `cargo check -p nd-cli`。
- `cargo check -p nicedb-app`：原 GUI Rust 应用编译检查通过。
- `cargo clippy --locked --workspace --all-targets -j 2 -- -D warnings`：完整 Workspace 严格检查通过，包含 GUI、原驱动和新增测试。
- `cargo fmt --all -- --check` 与 `git diff --check`。
- `app/ui/node_modules/.bin/svelte-check --tsconfig ./tsconfig.json --fail-on-warnings`：0 errors、0 warnings。
- `bash -n scripts/install-cli.sh`；安装脚本已在 `/private/tmp/nicedb-cli-install-20261127` 实际安装成功，安装后的 `version --json` 返回成功。默认安装根为 `~/.local`，不把二进制装到仓库工具链缓存。
- `cargo build --release --locked -p nd-cli --bin nicedb-cli` 已生成独立可执行文件。
- 可执行文件 `target/release/nicedb-cli`：Mach-O 64-bit executable arm64，约 69 MB。`otool -L` 仅列出 macOS 系统库/框架，没有 Tauri/WebKit 或 Node/Python 运行时链接。
- `nicedb-cli version --json` 实测返回协议 v1 的单个 JSON envelope。

运行测试命令：

```sh
cargo test --release --locked -j 2 \
  -p nd-cli -p nd-store -p nd-core -p nd-pack -p nd-secrets
```

合计 **57 个新增独立测试用例通过**（锁测试另派生一个子进程执行同一用例，不重复计数）：

|测试文件|数量|覆盖|
|---|---:|---|
|`crates/nd-cli/tests/parser.rs`|20|五行/中文/英文/URI/JDBC/JSON/CSV/混合批次、IPv6、CRLF、特殊字符及密码首尾空格、未知字段、字段冲突、重复 JSON 键、默认生产环境和 TLS verify、只修改指定字段、调试和协议脱敏、内联 endpoint/host 凭据拒绝|
|`crates/nd-cli/tests/management.rs`|16|共享业务层 CRUD/copy、持久化后 GUI/CLI Core/Store 分别重开互读、真实临时 SQLite 文件连接、dry-run、skip/error/update/rename、歧义拒绝、生产降级确认、Keychain/SQLite 故障注入补偿、补偿失败状态、空组清理、官方全部凭据槽加密往返、导入失败回滚、skip 不覆盖密码、批量测试并发上限/超时、模板继承拒绝和模型传播结果回读|
|`crates/nd-cli/tests/cli_protocol.rs`|7|真实可执行文件帮助/版本/路径/驱动 JSON、argv 密码拒绝、错误脱敏、JSONL 终结事件、隔离 HOME 的导入/查询/更新/移动/分组/工作区/SQLite 测试、占用拒绝、官方包名称歧义拒绝、秘密工作区变量拒绝、skip 返回真实 ID、历史坏 host 脱敏/复制拒绝|
|`crates/nd-cli/tests/ipc.rs`|10|真实 CLI 进程通过 GUI 同一 Core 读写；内存凭据保留；多客户端显式字段并发合并；GUI 版本拒绝；socket 权限、关闭、失效端点与重绑定；管理锁等待；输入捕获与相对路径；1,200 条预览/2,402 行 JSONL 反压；丢失或损坏回复不重放；旧撤销清理保护恢复 ID；live/dormant 会话删除保护及后台重连等待；全凭据槽复制、分组/工作区、加密逻辑备份恢复；实际写入开始后断开客户端仍完成事务|
|`crates/nd-store/tests/process_lock.rs`|4|独立 Store 互斥及释放、不同进程互斥、无 sidecar 协议旧 SQLite 写入者互斥、旧 SQLite 空闲读连接阻止 CLI 打开|

IPC 用例只使用临时目录中的 Unix socket，凭据由 Memory 或受控暂停写入的 SecretStore 提供。断开用例在凭据写入开始信号后才关闭客户端，避免把“写入内核缓冲区”等同于“GUI 已接受操作”。

TCP 用例只连接 `127.0.0.1` 上的挂起测试服务，显式设置测试目标 `tls=disable`；验证两路并发和每连接超时，不发送数据库认证数据。CLI 正式默认仍为 `tls=verify`。运行此测试需要环境允许本地 TCP 监听。

所有配置测试使用内存 Store 或临时目录。真实 CLI 场景先检查 `config path` 位于临时 HOME，确认后才执行变更。凭据测试使用 `nd-secrets::Memory` 或故障注入 SecretStore，不写个人现有连接及系统 Keychain 条目。

首次运行暴露的问题均保留为实际修正：SQLite 原驱动不接受 `:memory:`，已改用真实临时文件；OS 沙箱禁止监听，已在允许 loopback 的环境运行；并行测试 fork 会短暂继承其他测试线程的 flock，锁测试已串行隔离。没有将这些失败算作通过。

## 使用文档与输入模板验证

本次文档扩充直接使用 `target/release/nicedb-cli` 校验，没有修改 CLI 实现：

- `docs/examples/nicedb-cli/` 的 8 个完整输入模板共 27 条记录，全部通过 `connection parse --file ... --json`；输出未出现模板中的 EXAMPLE_* 密码值。
- 在 `/private/tmp/nicedb-cli-doc-check-a40ae864` 临时 HOME 下，先确认 `config path` 指向隔离目录，再完成 17 次成功命令调用：新增、查询、移动、文件夹重命名和树、工作区创建/重命名/查询、真实本地 SQLite 连接测试、MySQL 元数据局部补丁、导入预览与 JSONL 实际导入。
- 验证预览不增加连接数量、默认 skip 返回实际既有 ID，以及 JSONL completed 的 created/skipped 统计。补丁模板成功保留原驱动并更新 host/name/session。
- 上述场景未提供真实凭据，未连接远程数据库；不作为系统 Keychain 弹窗、远程 TLS/SSH 或真实 GUI 的实测证据。
- 手册和模板说明的 31 个本地链接/目录锚点通过检查；28 个 Bash 代码块通过 `bash -n`，Markdown 围栏配对检查通过。

## GUI 与 CLI 在线共用实机验证

环境为当前 macOS arm64，使用本仓库实际生成的 `NiceDB.app` 与 `target/release/nicedb-cli`。临时配置位于 `/private/tmp/ndgui-7ozidzbm/Library/Application Support/app.nicedb.desktop/`，本地数据库为同目录上级的 `smoke.sqlite`；没有使用真实远端数据库凭据。

- GUI 保持打开且持有原 SQLite 排他锁时，独立 SQLite 读取被锁拒绝，CLI 的 `connection list` 仍成功，确认走 GUI 所有者 IPC。
- CLI 在线新增 `CLI While GUI` 后，不手动刷新，GUI 连接树自动出现该连接，计数由 1 变成 2。
- GUI 打开预置 SQLite 连接，显示 SQLite 3.53.2，并执行 `SELECT * FROM smoke;`，得到 1 行测试数据。
- 通过真实 GUI 新建 `GUI Created Smoke`，CLI 在线 list 立即读到其 ID、路径和只读设置，计数为 3。
- 保持旧连接编辑表单未保存，CLI 将连接名称更新为 `IPC CLI Updated`；GUI 尝试保存旧表单时显示版本冲突文案，拒绝覆盖。取消表单后连接树仍显示 CLI 新名称，后续 CLI 查询也确认新名称保留。
- 临时测试 GUI 已退出（PID 56852 已不存在），CLI 随后独立读取同一临时配置成功。原有同名 GUI 实例保持运行。
- 当前 GUI release 构建、Vite 生产构建通过；应用使用本机 ad-hoc 签名打包。依赖声明为 `app/src-tauri/Cargo.toml` 的本地 `nd-cli`，Cargo.lock 同步，不从 registry 添加另一个同名包。

本轮暴露并修正：异步停止 listener 后不能仅靠一次 yield 假定关闭完成；发现阶段 peer 查询可能与关闭竞争，未发送请求时仍由 Store 锁仲裁回退。断开写入用例最初误把 socket 写完当作执行接受，现改用凭据写入的显式同步信号。修改依赖期间已启动的 Cargo 构建使用旧依赖图导致过渡期编译失败，最终稳定源码重新构建与测试通过。未跳过失败用例。

## 尚未实测或能力边界

- 尚未覆盖所有 GUI 交互和所有驱动的实机矩阵；本次已完成上述真实 GUI/CLI 双向互通、SQLite 查询及旧表单冲突验证。
- 未验证真实 macOS Keychain 权限弹窗、应用签名/访问控制行为或真实账号凭据的 GUI/CLI 互通。系统凭据调用复用原 `Keychain`，未创建替代存储。
- 未连接真实远程 MySQL/PostgreSQL 等服务器；18 个原有驱动的编译和调用路径已核对，完整 TLS/SSH/Proxy/原生客户端矩阵未进行实机认证测试。
- 未在 Linux/Windows 编译运行；保留原平台凭据实现，进程锁使用 Rust 标准库跨平台 API。
- 不承诺系统 Keychain 与 SQLite 在 SIGKILL/断电/abort 时的跨资源原子性；已验证可处理错误的事务回滚与凭据补偿，以及补偿失败明确报错。
- backup/restore 是官方加密逻辑包的备份/合并，不能恢复外部证书、SSH known_hosts、原生客户端或全部本机偏好；不覆盖原配置文件。
- 对不能安全映射的厂商 JDBC 语法、URI 选项及可能夹带凭据的 opaque 字段明确拒绝；具体支持范围见使用文档。
- 在线 IPC 已在当前 macOS 实机验证。Linux 使用同一 Unix 实现但未实机验证；Windows 尚未实现命名管道，保持原安全互斥。旧 GUI 不提供 IPC，仍返回配置占用。
