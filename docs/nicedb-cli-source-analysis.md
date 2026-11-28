# 源码核查与最小侵入方案

## 实际源码依据

|问题|依据|结论|
|---|---|---|
|Workspace|根 `Cargo.toml`、`rust-toolchain.toml`|resolver 3、edition 2024、Rust 1.98，成员 `crates/*` 和 Tauri app；新增 crate 自动纳入|
|连接模型|`crates/nd-store/src/connections.rs`|ConnectionProfile、Environment、SessionOptions、Template、raw_fields；target 使用 nd-driver 的 tagged enum|
|持久化|`crates/nd-store/src/lib.rs`、`migrations.rs`、14 个 SQL migration|rusqlite，WAL、外键，save_connection/delete_connection 有 SQLite 事务；不改 schema|
|配置路径|`app/src-tauri/src/lib.rs::run`、`cli.rs::data_dir/open_core`、`tauri.conf.json`|Tauri app_data_dir 与 dirs data_dir + `app.nicedb.desktop`；文件 `nicedb.sqlite`，目录 0700、文件 0600|
|标识|`app/ui/src/components/ConnectionDialog.svelte`、`app/ui/src/lib/org.svelte.ts`、`nd-store/src/transfer.rs::new_id`|GUI crypto.randomUUID、导入 UUID v4；CLI 同样使用 UUID v4|
|凭据|`nd-secrets/src/lib.rs`、`nd-core/src/session.rs::secret_key/secret_names/resolve`|service `app.nicedb.desktop`，UUID/slot；password、ssh、proxy、tls-key、8 个跳板密码；None 保留，空字符串删除；Windows 有受安全偏好控制的 DPAPI fallback|
|文件夹|`nd-store/src/folders.rs`、`0004_folders.sql`|parent 构成树，move_node 处理排序/循环，delete_folder 原语义会将内容移至父层；CLI 额外拒绝非空删除|
|工作区|`nd-store/src/workspaces.rs`、`0005_workspaces.sql`|Workspace 保存 folders/connections 成员 ID、vars、session；不是每条连接只有一个 workspace|
|GUI 调用链|`app/src-tauri/src/commands.rs`、`org.rs`|connection_save/test/delete 调 Core；folders/workspaces 调 Core.store 的 Store API；没有必要搬移整个 Tauri Command|
|驱动|`nd-driver/src/target.rs`、`nd-core/src/session.rs::connect_target`、`app/ui/src/lib/drivers.ts`|18 个 Target 分支，match 编译注册；Core.test_connection -> resolved/dial -> nd-net route -> connect_target -> session init；保留安全路径|
|加密包|`nd-core/src/org.rs`、`nd-store/src/transfer.rs`、`nd-pack/src/lib.rs`|官方对象 snapshot/preview/apply，Argon2id + XChaCha20Poly1305；原 export 只采集数据库密码，原 import 先 commit 再写凭据|
|缓存与并发|`nd-core/src/lib.rs`、`session.rs`、UI `connections.svelte.ts` / `org.svelte.ts`|Core Arc<Mutex<Store>> 只解决进程内访问；GUI 有连接列表和 live session 缓存，原实现缺少跨进程锁/刷新通知；现在保留单一 Store 所有者，并通过 Unix IPC 复用 GUI Core、操作锁、版本检查和快照刷新|
|已有 CLI|`app/src-tauri/src/cli.rs`、`main.rs`|已有 `nicedb run --conn ...`，执行 SQL，未提供连接管理。新 CLI 不链接 Tauri，不改变其 SQL runner 功能|

没有新增第二个配置数据库、HTTP 服务或 GUI。没有改变 ConnectionProfile / Target / Keychain 标识，没有新增数据库迁移。

## 核心修改及原因

1. `nd-store/src/lib.rs`：在 Store 层持有 OS 文件锁，覆盖 GUI、旧 SQL runner、新 CLI；SQLite EXCLUSIVE WAL 锁覆盖不遵循 sidecar 协议的旧进程。因为初始化会迁移，读命令也采取排他访问。新增共享 data_dir，避免配置路径分叉。内存 Store 不加文件锁。
2. `nd-store/Cargo.toml`：复用 app 已使用的 dirs 7，不创造新的路径规则。
3. `app/src-tauri/src/cli.rs`：原 SQL runner data_dir 调用共享函数，其他行为保留。
4. `nd-core/src/management.rs`：集中保存/删除的 Keychain 旧值快照、写入和补偿，SQLite 提交失败时回滚凭据；安全复制凭据的内部 API。没有公开读取明文密码的方法。
5. `nd-core/src/session.rs`：原有 save/delete 入口转到上述一致性操作，保留 production guard、审计和 live session 更新；GUI 和 CLI 使用同一实现。
6. `nd-store/src/transfer.rs`：原 apply_import 外增加 commit 前 hook，默认 API 行为不变，供 Core 在一个现有 SQLite 导入事务内协调凭据。
7. `nd-core/src/org.rs`：导出采集全部原有凭据槽；导入在 SQLite commit 前写凭据并补偿失败；导出 decode_package/apply_package 入口允许 CLI 对同一份内存包验证/预览/应用，消除重复读路径的 TOCTOU。
8. `nd-core/src/error.rs`：新增 Compensation 明确区分自动恢复失败，CLI 返回 8；未把敏感原始错误输出到协议。
9. `nd-core/src/lib.rs`：注册 helper、共享入口、管理操作锁和外部修改版本；旧 GUI 保存检查版本，防止失效快照覆盖 CLI 修改。

新增功能和协议集中在 `crates/nd-cli`。根 workspace 已有通配符，不添加冗余显式成员。安装脚本和文档在 scripts/docs。用户原有 UI 与 build-macos 脚本修改不属于本任务，不触碰。

## 安全边界与验证要求

- 未提供新字段时保留旧配置/凭据。重名不能用于批量静默更新；精确 ID 优先。
- 不回显输入值、Keychain 原始错误、数据库驱动原始错误。拒绝 argv 密码；完整配置迁移只能加密导出。
- 跨 SQLite / Keychain 的补偿覆盖可处理错误，不能声称 SIGKILL/断电原子性；详见使用文档。
- backup 复用官方逻辑包，restore 是合并而非原配置文件覆盖。包不完整覆盖本机环境，明确标明局限。
- 自动化验证使用隔离内存/临时 SQLite 和 Memory SecretStore 故障注入；它能验证同一业务层和格式互通，但不能代替真实 macOS Keychain 权限弹窗、GUI 实机点击和各数据库远程认证验证。

CLI 输入层额外遵循模板继承：未声明 override 的 target/session 修改明确拒绝；批量操作每项刷新 Store 并读回实际保存结果，防止模型传播使缓存和返回值过时。模板传播 dry-run 不做猜测，明确提示使用 GUI 审阅。官方包导入复用 nd-store 的 valid_name/secret_like 公共规则拒绝秘密工作区变量，不创建另一套变量规则。

共享 Core 新增 Compensation 错误后，既有 GUI 的 bindings.ts 错误联合类型、api.ts 错误映射和 en/it/zh-CN 文案同步补齐。仅维持现有错误处理兼容性，不增加 GUI 界面，也不覆盖此前 UI 修改。

## GUI 与 CLI 在线共用增量

用户追加要求允许 GUI、CLI 同时使用后，保留 Store 生命周期锁，以单一所有者的 IPC 方式扩展，而非取消锁或外部覆盖配置。

- `nd-cli/src/execute.rs`：从原 main 提取同一命令校验与执行器；CLI 端 prepare 读取输入/口令并固定输出路径，GUI 只执行已捕获请求，不访问终端或重新读取输入文件。
- `nd-cli/src/ipc.rs`：Unix socket、0600/0700、双方内核 peer UID 校验、帧大小和接收连接上限、流式协议事件、明确未知结果错误。请求已发送后不自动重试。未引入 HTTP 或明文请求落盘。
- `nd-cli/src/protocol.rs`：任务局部事件出口；同一批量实现可写 CLI STDOUT 或 IPC 流，不向 GUI 普通日志写凭据。
- `nd-core/src/lib.rs`：管理操作锁覆盖完整读/合并/凭据/提交；外部修改版本用于旧 GUI 请求拒绝；清除已恢复 ID 的旧 trash 记录，避免旧撤销计时器误删新凭据。
- `app/src-tauri/Cargo.toml` 与 `lib.rs`：显式依赖 nd-cli 库，取得 Store 锁后启动 IPC；GUI 退出停止接收并等待当前管理操作。
- `commands.rs`、`org.rs`：GUI 修改也取得同一操作锁并检查外部版本；新增 management_snapshot 在同一锁下返回版本及配置快照。会话创建和官方包导出/预览也纳入协调，避免删除检查和导出快照竞争。
- `api.ts`、`bindings.ts`、`org.svelte.ts`、App 和既有连接/工作区/导入对话框：订阅变更、串行刷新一致快照、失效保存检查及翻译。修改集中于同步入口，保留原界面和未提交的其他功能改动。

在线通道当前实现 Unix；Windows 仍采用原安全互斥。无 schema、Target 或 Keychain key 迁移。原 `nicedb run` SQL runner 不属于新管理 IPC 的命令范围。

IPC 命令执行使用 NoSubscriber 任务上下文，避免 GUI 的 tracing 设置把请求中的驱动诊断写入普通日志；`nd-net` 与 PostgreSQL 已有后台任务显式继承当前 subscriber，保留普通 GUI 任务的日志行为。`nd-core/upkeep.rs` 在 live→dormant 转移时同时持有两张会话表的锁，配合删除检查，避免休眠切换窗口绕过会话占用保护。输入路径按调用方工作目录解析，仅归一化显式提供的路径字段，不改写省略字段。

`Core::reconnect` 在业务层取得管理操作锁，覆盖 upkeep 自动重连和查询触发重连，防止配置/多槽凭据写入中间状态被重连读取；GUI 显式重连入口使用该内部锁，不重复取锁。GUI 的仅改颜色/标记动作从最新列表重建显式补丁，避免旧上下文菜单携带整份旧连接覆盖 CLI 修改。
