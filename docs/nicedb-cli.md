# NiceDB CLI 完整使用手册

`nicedb-cli` 是 NiceDB Fork 的独立 Rust 管理工具，供终端、Shell 脚本和外部软件使用。它与 GUI 共用连接配置、SQLite 存储、业务层及系统 Keychain，不运行 HTTP 服务，也不创建第二套连接库。本文对应当前仓库实现；协议版本为 `1`，程序版本以 `nicedb-cli version --json` 为准。

## 目录

- [快速开始](#快速开始)
- [构建和安装](#构建和安装)
- [命令与参数总表](#命令与参数总表)
- [连接管理](#连接管理)
- [输入格式与本地解析](#输入格式与本地解析)
- [批量导入与重复处理](#批量导入与重复处理)
- [文件夹与工作区](#文件夹与工作区)
- [TLS、SSH、Proxy 与高级配置](#tlssshproxy-与高级配置)
- [驱动与连接测试](#驱动与连接测试)
- [加密导出与备份恢复](#加密导出与备份恢复)
- [JSON、JSONL 与退出码](#jsonjsonl-与退出码)
- [自动化集成](#自动化集成)
- [配置、凭据与并发](#配置凭据与并发)
- [故障排查](#故障排查)
- [当前限制与验证范围](#当前限制与验证范围)

## 快速开始

macOS/Linux 上，使用本次更新后的 NiceDB GUI 和 CLI 可以同时操作：GUI 运行时 CLI 自动通过本地 IPC 调用同一个配置业务层；GUI 关闭时 CLI 直接打开配置。无需切换参数。必须同时升级 GUI 和 CLI，旧 GUI 不提供此接口，仍会被安全锁保护。

```bash
nicedb-cli version --json
nicedb-cli config path --json
nicedb-cli driver list --json
nicedb-cli doctor --json
nicedb-cli connection list --json
```

新增一条 MySQL 连接，密码通过无回显终端输入：

```bash
nicedb-cli connection add \
  --driver mysql --name '商城测试库' \
  --host db.example.com --port 3306 --database shop --user test_ro \
  --environment staging --password-prompt --json
```

从结果的 `data.id` 获取连接 ID。文中的 `CONNECTION_ID`、`FOLDER_ID`、`WORKSPACE_ID` 均需替换为真实 ID；不能用连接名称代替 ID。

```bash
nicedb-cli connection get --id CONNECTION_ID --json
nicedb-cli connection test --id CONNECTION_ID --timeout 15 --json
nicedb-cli connection update --id CONNECTION_ID --name '商城只读库' --json
```

macOS 剪贴板导入，先预览再执行：

```bash
pbpaste | nicedb-cli connection parse --stdin --json
pbpaste | nicedb-cli connection import --stdin --group '测试环境' --dry-run --json
pbpaste | nicedb-cli connection import --stdin --group '测试环境' --jsonl
```

`parse` 不打开配置库、不保存连接、不测试网络。`import --dry-run` 不提交连接、分组或凭据修改，但仍需打开存储并加锁，可能触发目录创建、数据库初始化和兼容迁移。预览通过不代表远端数据库或 Keychain 一定可用。

可直接下载、复制和修改的输入样例见 [模板目录](examples/nicedb-cli/README.md)。模板密码均为演示占位值。

## 构建和安装

从仓库根目录执行，使用 `rust-toolchain.toml` 指定的工具链：

```bash
cargo build --release --locked -p nd-cli --bin nicedb-cli
./target/release/nicedb-cli version --json
./scripts/install-cli.sh
```

脚本默认安装到 `~/.local/bin/nicedb-cli`；首个参数为安装前缀：

```bash
./scripts/install-cli.sh "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
nicedb-cli help
```

仅构建无需安装。若使用仓库缓存中的 Rust 工具链而未加入 PATH：

```bash
export CARGO_HOME="$PWD/.cache/cargo"
export RUSTUP_HOME="$PWD/.cache/rustup"
export PATH="$CARGO_HOME/bin:$PATH"
cargo build --release --locked -p nd-cli --bin nicedb-cli
```

当前优先验证 macOS Apple Silicon；Rust 代码保持跨平台，其他平台仍需对应系统凭据后端和驱动运行依赖。CLI 运行无需 Python、Node.js 或 jq。首次构建包含 DuckDB bundled C++，需要本机编译工具，耗时和磁盘占用较大。Oracle、DB2、ODBC 等可能依赖本机数据库客户端；`driver list` 不能验证这些依赖。

相关测试命令：

```bash
cargo test --release --locked -p nd-cli -p nd-store -p nd-core -p nd-pack -p nd-secrets
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

升级前可先创建加密逻辑备份，再构建、替换可执行文件。卸载 CLI 只需移除安装的可执行文件；不要删除 NiceDB 的配置目录或 Keychain 条目。

## 命令与参数总表

所有命令均接受 `--json` 或 `--jsonl`，两者互斥。耗时批量任务建议用 `--jsonl`。表中的参数之外，不应向命令传入其他业务参数。

|命令|业务参数|
|---|---|
|`help` / `-h` / `--help`|无|
|`version` / `-V` / `--version`|无|
|`config path`|无|
|`doctor`|无|
|`driver list`|无|
|`connection list`|无|
|`connection get`|`--id` 必需|
|`connection parse`|`--file` 或 `--stdin`|
|`connection add`|连接输入参数和密码输入参数；恰好一条记录|
|`connection update`|`--id` 必需；连接输入参数、密码输入参数、`--confirm`|
|`connection delete`|`--id`、`--yes` 必需|
|`connection copy`|`--id`、`--name` 必需；可选 `--folder`|
|`connection move`|`--id`、`--folder` 必需|
|`connection import`|`--file` 或 `--stdin` 必需；连接输入参数、密码输入参数、`--group`、`--conflict`、`--dry-run`、`--confirm`；官方包可用口令输入参数|
|`connection export`|`--out` 必需；可选 `--id` 和口令输入参数|
|`connection test`|已保存连接：`--id` 或 `--all`；临时连接：`--driver`、`--stdin` 或 `--file` 及连接参数、密码参数，可选 `--tls`；可选 `--concurrency`、`--timeout`|
|`folder list` / `folder tree`|无|
|`folder create`|`--name` 必需；可选 `--parent`|
|`folder rename`|`--id`、`--name` 必需|
|`folder delete`|`--id`、`--yes` 必需；仅可删除空文件夹|
|`workspace list`|无|
|`workspace create`|`--name` 必需；可选 `--folder` 和 `--id`，此处 `--id` 是成员连接 ID|
|`workspace rename`|`--id`、`--name` 必需，此处 ID 是工作区 ID|
|`backup create`|`--out` 必需；口令输入参数|
|`backup restore`|`--file`、`--yes` 必需；可选 `--conflict`、`--dry-run`、口令输入参数|

连接输入参数：`--file`、`--stdin`、`--driver`、`--name`、`--host`、`--port`、`--database`、`--user`、`--environment`、`--folder`。`--file` 与 `--stdin` 互斥。

密码输入参数：`--password-prompt` 或 `--password-stdin`。口令输入参数：`--passphrase-prompt` 或 `--passphrase-stdin`。同类参数互斥。一个 STDIN 只能用于一种输入：不能同时传连接文本和独立密码或包口令。交互式输入要求 STDIN 连接终端；流水线应使用文件加独立口令 STDIN，或把凭据放在连接文本的安全输入流中。

只支持 `--name VALUE` 形式，不支持 `--name=VALUE`；选项不可重复。没有分页、模糊名称查询、`--force`、级联删除或 `--password TEXT`。不提供带明文密码的命令参数。

## 连接管理

### 查询和定位

```bash
nicedb-cli connection list --json
nicedb-cli connection get --id CONNECTION_ID --json
```

查询返回安全摘要，包含 ID、名称、分组、环境、驱动和可用的主机/端口/数据库/用户/文件路径，以及 TLS、SSH、Proxy、客户端证书状态。不会返回密码、Token、完整 URI、初始化 SQL 或原始完整连接配置。摘要不适合当作无损迁移文件；完整迁移使用加密导出。

### 新增

可用显式选项、JSON 文件或 STDIN，必须恰好一条记录：

```bash
nicedb-cli connection add --file connection.json --json
nicedb-cli connection add --stdin --json < connection.json
nicedb-cli connection add --driver postgres --name '分析库' \
  --host pg.example.com --database analytics --user report_ro \
  --environment development --password-prompt --json
```

名称缺失时，网络连接使用明确的主机名作为名称；本地文件连接必须提供名称。新连接默认环境为 `production`，建议主动指定环境。缺失用户名和数据库名不会被猜成 root、admin 或某个库名。新建后不自动测试连接。未提供密码时不会自动弹出密码提示；需要时显式使用密码输入参数。

新增连接生成 UUID v4；`add --id` 被拒绝。受控导入可在输入对象中包含 ID，优先通过 `connection import` 管理。单条 add 不执行批量导入那样完整的端点重复检测；需要重复策略时使用 import。

### 局部更新

```bash
nicedb-cli connection update --id CONNECTION_ID --host new-db.example.com --port 53306 --json
nicedb-cli connection update --id CONNECTION_ID --password-prompt --json
nicedb-cli connection update --id CONNECTION_ID --file docs/examples/nicedb-cli/patch.json --json
```

更新只修改显式提供的字段。省略密码、SSH、TLS、Proxy、session 等字段会保留原值；`target` 和 `session` 按显式子字段合并。不能改变现有连接的 driver 或 ID。

```json
{
  "name": "商城只读库",
  "target": {"host": "192.0.2.20"},
  "session": {"keepalive_secs": 30}
}
```

这是补丁，必须应用于支持这些字段的既有连接，不能单独当成新连接导入。更新时使用 `{"folder":null}` 移到根目录；`--folder root` 的特殊值仅适用于 copy/move。

|凭据输入|更新语义|
|---|---|
|省略某个凭据|保留原槽|
|`"secrets":{"password":null}`|保留原密码|
|`"password":""` 或 `"secrets":{"password":""}`|删除密码槽|
|非空字符串|设置/替换对应槽|
|顶层 `"password":null`|非法输入|

CSV 空密码单元格也表示显式空字符串；只想保留原密码时，移除整个 password 列。清除凭据可能使后续连接失败，请在明确需要时操作。

环境可为 `local`、`development`、`staging`、`production`。生产连接降级到其他环境，必须额外确认**修改前的连接名称**：

```bash
nicedb-cli connection update --id CONNECTION_ID \
  --environment staging --confirm '原连接名称' --json
```

`--yes` 不能替代 `--confirm`。模板跟随连接只允许更新在 GUI 中声明为 override 的 target/session 字段；变量绑定字段也可能被拒绝，需要先在 GUI 处理继承或 raw_fields。涉及模型传播的 dry-run 会拒绝相应条目，避免预览与实际传播不一致。

### 复制、移动、删除

```bash
nicedb-cli connection copy --id CONNECTION_ID --name '商城副本' --folder FOLDER_ID --json
nicedb-cli connection copy --id CONNECTION_ID --name '根目录副本' --folder root --json
nicedb-cli connection move --id CONNECTION_ID --folder FOLDER_ID --json
nicedb-cli connection move --id CONNECTION_ID --folder root --json
nicedb-cli connection delete --id CONNECTION_ID --yes --json
```

copy 生成新 UUID，复制可安全持久化的配置及全部凭据槽；省略 folder 时沿用原分组。旧配置含无法排除内联凭据的 opaque 字段时，复制可能被安全检查拒绝。move 保持原 ID。delete 必须显式 `--yes`，按精确 ID 删除，并通过共享业务层处理凭据；不会按同名连接批量删除。

## 输入格式与本地解析

解析完全在本地完成，不调用外部 AI 或解析服务。输入须为 UTF-8；支持 LF、CRLF。普通文本/JSON/CSV 和独立密码 STDIN 限制 16 MiB；官方包文件限制 32 MiB，IPC 序列化请求上限 128 MiB。文件和交互输入均在 CLI 端读取，GUI 不会读取 CLI 的 STDIN，也不重新打开输入文件。

```bash
nicedb-cli connection parse --file docs/examples/nicedb-cli/connections.json --json
nicedb-cli connection parse --stdin --json < docs/examples/nicedb-cli/mixed.txt
```

parse 仅接受 file/stdin，不接受 driver/name 等覆盖参数。输出含安全连接摘要与 `passwordSupplied`，不会回显密码。未知字段、冲突字段、重复 JSON 键、不支持的 URL 参数及有歧义的地址会报错。

### 五行格式

```text
mysql
商城测试库
192.0.2.10:53306/test
test_ro
EXAMPLE_PASSWORD
```

顺序为驱动、名称、地址、用户、密码。密码行不 trim；其他位置字段会去除首尾空白。地址可含端口和数据库名，IPv6 带端口时使用 `[2001:db8::10]:5432/shop`。不应把有歧义的裸 IPv6 尾部数字当成端口。

### 中英文键值对

```text
数据库类型：mysql
连接名称：商城测试库
地址：192.0.2.10:53306/shop
用户名：test_ro
密码=EXAMPLE_PASSWORD
```

分隔符支持英文冒号、中文冒号、等号，字段顺序可变。**密码值是分隔符后的全部字符**：`密码: abc ` 的密码以一个空格开头、一个空格结尾。推荐 `密码=...`，避免人为加入排版空格。密码中冒号、等号、中文、`@` 等均保留；多行密码用 JSON 或带引号的 CSV 表达。

|规范字段|可识别标签|
|---|---|
|driver|type、dbtype、类型、数据库类型|
|name|名称、连接名、连接名称|
|host|hostname、主机、主机地址、ip|
|address|地址、连接地址|
|port|端口|
|database|dbname、databaseName、数据库、库名|
|user|username、用户名、账号、用户|
|password|pwd、密码|
|uri|url、jdbc|
|folder|group、分组、文件夹|
|environment|env、环境|

其他规范字段包括 `id`、`tls`、`path`、`read_only`、`target`、`session`、`color`、`mark`、`secrets`。对象/数组字段优先通过 JSON 表达。字段 `folder/group/分组` 的值是**已存在的文件夹 ID**；创建名为“测试”的新根分组应使用 `--group 测试`。

### 数据库 URI 与 JDBC

```text
postgresql://report_ro:EXAMPLE_PASSWORD@[2001:db8::10]:5432/shop?sslmode=verify-full
mysql://test_ro:EXAMPLE_PASSWORD@db.example.com:3306/shop
jdbc:mysql://db.example.com:3306/shop?user=test_ro&password=EXAMPLE_PASSWORD
jdbc:sqlserver://db.example.com:1433;databaseName=shop;user=test_ro;password=EXAMPLE_PASSWORD
```

含凭据的 URI 只能经文件或 STDIN 输入，不放在命令参数中。用户名、密码、数据库名支持 percent decoding；URI 中空白必须编码，例如空格 `%20`、`@` 为 `%40`、`#` 为 `%23`。片段 `#...` 被拒绝。

URI query 支持用户、密码、数据库标签，以及 `sslmode`、`ssl`、`tls`：`sslmode=verify-full/verify-ca` 映射为 verify，disable 映射为 disable；`ssl/tls=true/verify`、`false/disable`、`insecure` 按明确模式映射。无法精确对应模型的 `sslmode=prefer/allow/require` 被拒绝。`rediss` 显式启用 verify；普通 redis 也遵循默认 verify，确需关闭须显式指定。

SQL Server JDBC 仅支持上述 databaseName/user/password 等已支持属性，不支持花括号转义、encrypt、trustServerCertificate 等厂商属性。Oracle thin 等专用 JDBC 语法尚不支持。不能把通用 JDBC 解析等同于完整实现各厂商 JDBC 参数。

本地文件 URI 仍需名称，可写为 JSON：

```json
{"name":"本地 SQLite","uri":"jdbc:sqlite:/absolute/path/data.sqlite"}
```

### JSON 与 CSV

JSON 支持对象或对象数组；空数组、非对象元素、未知字段和冲突值会拒绝：

```json
[
  {"driver":"mysql","name":"商城测试库","host":"192.0.2.10","port":53306,"database":"shop","user":"test_ro","password":" EXAMPLE_PASSWORD ","environment":"staging"},
  {"name":"本地 SQLite","target":{"driver":"sqlite","path":"/absolute/path/data.sqlite","read_only":true}}
]
```

CSV 第一行是列名，使用同样的规范字段或别名，逗号分隔，遵循 CSV 引号规则；引号内允许逗号、换行和双引号转义，密码不会 trim：

```csv
driver,name,host,port,database,user,password,environment
mysql,商城测试库,192.0.2.10,53306,shop,test_ro," EXAMPLE_PASSWORD ",staging
```

驱动别名包括 postgresql/pgsql→postgres、mariadb→mysql、mssql→sqlserver、mongo→mongodb、sqlite3→sqlite、cockroachdb→cockroach。原生 `target.driver` 应使用规范值。

### 多记录与混合格式

文本记录可用空行或单独一行 `---` 分隔，也支持连续 URI、连续五行块和重复类型标签划分记录。推荐明确分隔；不要依赖密码空白行来表示任意多行密码。输入存在冲突或无法确定字段时会返回错误，不猜测用户名、库名或认证参数。

## 批量导入与重复处理

```bash
nicedb-cli connection import --file connections.csv --group '测试环境' --dry-run --json
nicedb-cli connection import --file connections.csv --group '测试环境' --conflict skip --jsonl
nicedb-cli connection import --file updates.json --conflict update --json
nicedb-cli connection import --file connections.json --conflict rename --json
```

显式选项与输入字段同时存在且值不一致时拒绝，不执行隐式覆盖。独立密码输入仅允许单条连接。输入 `folder` 与 `--group` 不能同时指定；group 是一个根分组的字面名称，不按 `/` 创建多层路径。重名分组无法唯一定位时拒绝。

重复检测使用精确 ID、去首尾空白并转小写的名称，或结构端点身份：driver/host/port/database/user/path/url/region/endpoint/dsn。TLS、SSH、Proxy、环境、session、AWS profile 不属于端点重复键；不会进行 DNS 解析、地址别名等价推断。ID 优先，名称或端点匹配多条时拒绝歧义。

|策略|已有重复连接|无冲突记录|
|---|---|---|
|skip（默认）|跳过，返回实际已保存连接 ID|新建|
|error|该条失败，继续其他独立条目|新建|
|update|仅合并显式字段；歧义拒绝|完整记录新建，非“只更新”模式|
|rename|新 UUID；名称冲突时加 ` (2)` 等后缀|新建|

rename 的端点重复记录若名称本来唯一，不一定加后缀。预览产生的新 UUID 仅本次预览使用，实际导入可生成不同 ID。

文本导入**逐条串行写入**，没有导入并发参数。结果含 created/updated/skipped/failed 统计和逐条结果。成功条目保留，不能把一次文本导入看作整个批次事务。单条配置与凭据写入失败时补偿；临时创建且未使用的空分组清理。补偿失败立即停止并返回 8。

格式/规范化/参数冲突通常在写入前整体拒绝；逐条语义、冲突、存储错误可导致部分成功，以退出码 9 和逐条原因报告。dry-run 不访问或写入凭据，不保证实际写入一定成功。官方包的预览/合并流程与文本批次不同，见下文。

## 文件夹与工作区

```bash
nicedb-cli folder list --json
nicedb-cli folder tree --json
nicedb-cli folder create --name '测试环境' --json
nicedb-cli folder create --name '商城' --parent FOLDER_ID --json
nicedb-cli folder rename --id FOLDER_ID --name '预发布环境' --json
nicedb-cli folder delete --id FOLDER_ID --yes --json
```

不提供级联删除；有子文件夹或连接时拒绝删除。先移动连接、处理子目录，再删除空文件夹。tree 展示文件夹及连接的层级关系，list 返回文件夹记录。

```bash
nicedb-cli workspace list --json
nicedb-cli workspace create --name '商城工作区' --folder FOLDER_ID --json
nicedb-cli workspace create --name '单连接工作区' --id CONNECTION_ID --json
nicedb-cli workspace create --name '组合工作区' --folder FOLDER_ID --id CONNECTION_ID --json
nicedb-cli workspace rename --id WORKSPACE_ID --name '商城排障' --json
```

工作区持有连接和文件夹 ID 列表，不是连接的独占归属。create 自动生成工作区 ID，`--id` 指初始成员连接；rename 的 `--id` 才指工作区本身。V1 一次 create 最多指定一个连接和一个文件夹，不能重复 `--id`；没有 CLI 工作区删除、成员更新、激活命令。工作区输出仅含安全摘要，不返回会话和变量。

## TLS、SSH、Proxy 与高级配置

简单选项不覆盖所有驱动功能；完整原生 `target` 使用 JSON。参考 [MySQL SSH/TLS/Proxy 模板](examples/nicedb-cli/mysql-ssh-tls.json) 和 [原生驱动模板](examples/nicedb-cli/native-targets.json)。证书、私钥、数据库文件路径需替换为本机真实路径，模板 parse 成功不表示这些文件存在或能够连接。

```bash
nicedb-cli connection parse --file docs/examples/nicedb-cli/mysql-ssh-tls.json --json
nicedb-cli connection add --file my-secure-connection.json --json
```

|配置|JSON 字段|
|---|---|
|TLS 模式|`target.tls`：verify / disable / insecure|
|自定义 CA|`target.ca_file`|
|客户端证书|`target.client_cert`：cert、key 文件路径|
|SSH|`target.ssh`：host、port、user、auth、jumps|
|SSH 认证|auth.method：password / key / agent；key 还需 path|
|Proxy|`target.proxy`：kind（socks5 / http）、host、port、user|
|会话设置|顶层 session，按原有模型显式合并|
|凭据|顶层 secrets：password、ssh、proxy、tls_key、jumps|

SSH auth 的 key.path 是私钥文件路径，不是私钥内容；`secrets.ssh` 对应 SSH 密码或私钥口令。`secrets.tls_key` 是 TLS 私钥口令。跳板凭据按 jumps 数组索引对应，持久化仅有 ssh-jump-0..7 八个槽，不要提供超过八项凭据。

相对数据库文件、证书和私钥路径在命令输入中按 CLI 当前工作目录解析，并保存为绝对路径，避免 GUI 与 Shell 工作目录不同导致指向不同文件。未显式提供的旧路径保持原值。

TLS 默认 verify，不会在测试失败后自动降级。insecure 关闭验证，disable 关闭 TLS；仅在明确接受对应行为时输入。驱动支持的能力以原有 Target/driver 为准，不能假定每个驱动均支持全部字段。

V1 严格合并已有结构，不支持需要新增变体字段的部分切换，例如 SSH agent→key、Redis single→sentinel、LibSQL file→remote；可在 GUI 调整，或给原本为 null 的可选组件赋完整对象。新输入的非空 opaque options/connect_string、含认证或 query 的 URL/endpoint，以及包含 URI/userinfo 的 host 会被拒绝，避免把凭据写入普通配置。凭据应进入 secrets 和 Keychain。

## 驱动与连接测试

```bash
nicedb-cli driver list --json
nicedb-cli connection test --id CONNECTION_ID --timeout 10 --json
nicedb-cli connection test --all --concurrency 4 --timeout 15 --jsonl
```

已保存连接测试使用 `--id` 或 `--all`，两者互斥，也不能与临时连接参数混用。并发默认 4，范围 1–64；每连接超时默认 15 秒，范围 1–3600。批量结果按完成顺序输出，不能依赖结果顺序与列表一致。测试复用原驱动、凭据、TLS、SSH、Proxy 和初始化流程，属于实际网络/数据库操作；初始化行为仍由连接原有配置决定。

|规范驱动|简化输入默认端口或要求|
|---|---|
|postgres|5432|
|mysql|3306|
|sqlserver|1433|
|cockroach|26257|
|mongodb|27017|
|clickhouse|8443，默认验证 TLS；选择 HTTP 时显式给端口|
|redis|6379，简化输入默认 verify|
|cassandra|9042|
|elasticsearch|9200|
|firebird|3050|
|oracle|1521|
|db2|50000|
|hana|30015|
|sqlite / duckdb|path，read_only 默认 false|
|libsql / dynamodb / odbc|需要完整原生 target，没有简化默认构造|

### 临时连接测试（不保存）

直接提供基本信息即可测试，不需要先执行 `connection add`，也不需要 ID 或名称：

```bash
nicedb-cli connection test --driver mysql --host db.example.com --port 3306 \
  --database shop --user test_ro --password-prompt --timeout 15 --json
```

外部应用可将密码写入子进程 STDIN（不要放入命令行参数）：

```bash
secret-provider read database-password | nicedb-cli connection test \
  --driver mysql --host db.example.com --port 3306 --database shop \
  --user test_ro --password-stdin --timeout 15 --json
```

也支持将单条 JSON、五行文本或其他现有解析器支持的单条连接配置通过 `--stdin` 或 `--file` 传入。例如：

```bash
nicedb-cli connection test --stdin --json
```

调用方将配置写入 STDIN 后关闭输入流。密码可以随结构化输入提供；同一 STDIN 不能同时承载独立密码。简化参数可显式指定 `--tls verify|disable|insecure`（默认保留驱动的安全配置，不自动降级）。仅支持单条临时连接；不允许指定已保存 ID、文件夹或 session 初始化配置。不保存连接、凭据或测试历史；临时测试在独立内存配置中完成，不依赖 GUI 或系统 Keychain，也不继承保存的工作区变量和驱动偏好。SSH 使用现有 known_hosts 信任文件，不自动信任陌生主机。连接测试仍会实际访问目标数据库；本地文件驱动遵循其 read_only 配置。结果沿用已有 JSON/JSONL 协议，返回的 ID 为临时 UUID，不能用于后续管理。

注册驱动不代表本机客户端依赖已就绪。超时限制每连接异步等待，底层原生阻塞调用的终止能力仍受驱动实现影响。测试结果只返回脱敏原因类别，例如 AUTH_FAILED、TLS_FAILED、ROUTE_FAILED、INITIALIZATION_FAILED、TIMEOUT、CONNECTION_FAILED、KEYCHAIN_ERROR，不回显可能含凭据的服务器原始错误。

## 加密导出与备份恢复

### 连接导出和迁移

```bash
nicedb-cli connection export --id CONNECTION_ID --out connection.nicedb --passphrase-prompt --json
nicedb-cli connection export --out connections.nicedb --passphrase-prompt --json
nicedb-cli connection import --file connections.nicedb --passphrase-prompt --dry-run --json
nicedb-cli connection import --file connections.nicedb --passphrase-prompt --conflict skip --json
```

指定 ID 时导出该连接及必要分组；省略 ID 时导出全部连接和文件夹。导出包含全部凭据槽，仅生成官方 Argon2id + XChaCha20Poly1305 加密包。输出扩展名必须为小写 `.nicedb`，拒绝覆盖已存在文件，Unix 新建权限 0600。没有明文密码导出或查询命令。

输出过程失败可能留下预留的空文件或未完成文件。必须检查退出状态和完成结果，不能仅根据文件存在判断备份成功；重试使用新文件名或人工确认后处理失败文件。

官方包仅经 `--file` 导入，不能走普通文本 STDIN。支持官方无密码 JSON 包输入，但 CLI 不提供带凭据明文包导出。包导入只支持 skip/error/rename，不支持 update；全量包不能表达显式字段补丁。不能为官方包使用文本导入的字段覆盖、group、独立连接密码或 confirm。加密包口令可提示输入，非交互环境需独立 STDIN。

### 逻辑备份和恢复

```bash
nicedb-cli backup create --out backup.nicedb --passphrase-prompt --json
nicedb-cli backup restore --file backup.nicedb --passphrase-prompt --dry-run --yes --json
nicedb-cli backup restore --file backup.nicedb --passphrase-prompt --conflict skip --yes --json
```

restore 即使 dry-run 也要求 `--yes`。它按官方对象 ID 映射进行逻辑合并，默认跳过重复项；`--yes` 不是覆盖已有内容或恢复全部本机设置。没有直接覆盖 SQLite 配置文件的恢复操作。

|包含|不包含或不承诺恢复|
|---|---|
|连接、文件夹、工作区及全部凭据槽|目标数据库里的业务数据|
|官方 snapshot 的历史、外观及库资源|外部 SQLite/DuckDB 数据库文件|
|脚本、片段、笔记、参数、生成配置、标记等官方附带对象|SSH 私钥、TLS 证书文件、known_hosts、本机客户端|
|官方支持的逻辑对象与映射|系统 Keychain 完整镜像、全部偏好、安全设置及完整活动会话状态|

CLI 不替换 settings。工作区变量沿用 GUI 的变量名和 secret_like 检查，不能用 PASSWORD/TOKEN 等变量绕过 Keychain 存明文。包解析、预览和应用使用同一份内存数据，避免预览后文件替换造成应用另一份内容。包内配置和凭据通过官方事务及提交前 hook 协调；跨资源崩溃边界见并发章节。

官方包 dry-run 返回 `dryRun/sealed/items` 等预览；实际合并返回 added/replaced/skipped 及各类资源计数。它们不应直接理解为连接数量。

## JSON、JSONL 与退出码

### JSON envelope

```json
{"protocolVersion":1,"success":true,"code":"OK","message":"completed","data":{}}
```

所有命令支持 `--json`，包括 help、version、输入错误。成功数据类型由命令决定：

|命令|data 主要结构|
|---|---|
|connection list|安全连接摘要数组|
|connection get/add/update/copy/move|单个安全摘要|
|connection parse|`connections:[{connection,passwordSupplied}]`|
|connection delete / folder delete|`id,deleted`|
|文本 connection import|created、updated、skipped、failed 计数及 results|
|connection test|total、failed、results，逐项含 id/success/code/message|
|folder list|文件夹记录数组，含 id/parent/name/tint/mark/collapsed|
|folder tree|kind/id/name 和可选 children 的树|
|workspace list/create/rename|工作区摘要，id/name/folders/connections|
|connection export / backup create|format/encrypted/scope/completeFilesystemBackup|
|config path|directory/database/lock/credentialService|
|version|version/protocolVersion|

连接摘要固定包含 id/name/folder/environment/driver/tls/ssh/proxy/clientCertificate，按驱动包含 host/port/database/user/path/read_only。无 TLS 字段的驱动 tls 可为 null。消费者应容忍新增字段，根据协议版本和命令识别结构，不依赖 JSON 字段顺序。

### JSON Lines 事件

`--jsonl` 每行一个完整 JSON envelope，并带 event 字段。文本批量导入和批量测试会发送实时事件；其他命令通常只有 completed。

|事件|含义|
|---|---|
|started|任务开始|
|connection_created / connection_updated|已处理创建/更新；dry-run 时是预览|
|connection_skipped|跳过，返回实际既有连接 ID|
|connection_tested|连接测试成功|
|connection_failed|单条导入或测试失败，具体原因见 data|
|progress|进度变化，不能据此认定全批成功|
|completed|最终结果，需结合 success/code 和进程退出码|

普通事件 message 通常为空，成功 code 为 OK。单条失败事件外层 code 可为 FAILED，具体原因在 data.code；终止错误 completed 使用实际错误 code。文本导入结果 index 从 0 开始。dry-run 的 created/updated 事件不表示真正落库，应检查 dryRun。

官方包导入使用 started/progress/completed，不承诺每连接 created 事件。语法检查失败可能直接只有失败 completed。进程被杀死或断电时不能保证 completed，一定结合退出状态处理。不要将普通事件成功或最后一条 progress 当作整个批次成功。

### 输出通道和退出码

STDOUT 用于业务结果。未选协议模式时，结果通常是无 envelope 的易读 JSON，help 为文本；普通错误写 STDERR，部分失败批次仍可在 STDOUT 返回结果。使用协议模式时不要依赖普通文本，STDOUT 不混入普通日志。外部程序也应保存 STDERR 作为诊断流，避免把它拼入 JSON。

|退出码|意义|建议处理|
|---|---|---|
|0|成功，包括 skip 和成功预览|读取 data|
|1|文件、存储、输出或通用错误|检查路径/权限，查看脱敏 code|
|2|命令、输入、格式或包错误|修正输入，勿盲目重试|
|3|ID 不存在|重新查询真实 ID|
|4|冲突、歧义或非空文件夹|明确策略/ID，处理子项|
|5|旧版进程占用、连接仍在使用或所有者正在退出|检查 code；升级 GUI，或断开待删除连接的会话后重试|
|6|确认不足或 Keychain 错误|补齐确认或检查系统凭据授权|
|7|连接测试失败/超时|检查逐连接 code|
|8|RECOVERY_REQUIRED，补偿失败|停止写操作，人工检查配置和凭据|
|9|批次存在失败|读取 results，保留成功项并针对失败项处理|

数字是进程状态，字符串 code 是机器可读原因；不要把它们混为一谈。脚本不能只看 STDOUT 是否非空判断成功。

## 自动化集成

### Shell 中保留退出码

```bash
#!/usr/bin/env bash
set -u
if nicedb-cli connection import --file connections.json --conflict skip --json > result.json; then
  printf '%s\n' '导入完成'
else
  status=$?
  printf '导入失败，退出码=%s，结果见 result.json\n' "$status" >&2
  exit "$status"
fi
```

不要在 `if ! command; then` 中再用 `$?` 获取原命令状态，那会拿到取反后的状态。使用管道消费 JSONL 时，Bash 应启用 pipefail，或分别记录生产者退出状态。

```bash
set -o pipefail
pbpaste | nicedb-cli connection import --stdin --conflict skip --jsonl > import-events.jsonl
nicedb-cli connection test --all --concurrency 4 --timeout 15 --jsonl > test-events.jsonl
```

### 非交互凭据输入

由可信密码管理器直接输出到 CLI，避免在命令参数和 Shell 历史里写真实密码：

```bash
# secret-provider 是调用方已有的密码管理器命令示意，需替换。
secret-provider read database-password | nicedb-cli connection update --id CONNECTION_ID --password-stdin --json
secret-provider read backup-passphrase | nicedb-cli backup create --out backup.nicedb --passphrase-stdin --json
secret-provider read backup-passphrase | nicedb-cli backup restore --file backup.nicedb --passphrase-stdin --yes --json
```

独立密码/口令 STDIN 只移除一个结尾 LF 及其前面的 CR，保留其余空格。文本本身含密码时直接用 `--stdin`，不要再加 `--password-stdin`。文件包含明文凭据时，由调用方设置严格权限、控制生命周期；CLI 不替调用方保护源文件。不要在启用 `set -x` 的脚本中处理真实凭据。

### 外部程序调用

使用参数数组启动可执行文件，不拼接 Shell 字符串；通过 stdin 发送敏感内容，分别读取 stdout/stderr，检查退出码并解析 envelope。例如 Rust 调用方已有 serde_json 时：

```rust
use std::process::Command;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = Command::new("nicedb-cli")
        .args(["connection", "list", "--json"])
        .output()?;
    let envelope: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    if !output.status.success() || envelope["success"] != true {
        return Err(format!("NiceDB CLI failed: {}", envelope["code"]).into());
    }
    println!("{}", envelope["data"]);
    Ok(())
}
```

CLI 可执行文件本身无需额外运行时。macOS/Linux 的本地 IPC 转发及 GUI 自动刷新同样适用于外部调用。IPC 请求发出后发生断连会返回 IPC_OUTCOME_UNKNOWN，操作可能已经提交，必须先查询结果再决定是否重试；CLI 不会自动重放写操作；GUI 已接受的请求可能在 CLI 被中断后继续完成。

## 配置、凭据与并发

```bash
nicedb-cli config path --json
nicedb-cli doctor --json
```

路径取自 `dirs::data_dir()/app.nicedb.desktop/nicedb.sqlite`，macOS 通常为 `~/Library/Application Support/app.nicedb.desktop/nicedb.sqlite`。以 config path 的实际输出为准，避免手工猜测其他平台路径。当前没有自定义配置库路径参数。

Keychain service 为 `app.nicedb.desktop`，条目标识为 `<connection UUID>/<slot>`，槽为 password、ssh、proxy、tls-key、ssh-jump-0..7。CLI 严格复用原凭据管理；Windows 原受保护 DPAPI 回退仍由原安全偏好控制。没有明文密码查询。错误、JSON 和调试摘要不回显敏感输入或原始驱动错误。

Store 继续在初始化前取得 OS 独占侧边锁 `nicedb.sqlite.lock`，SQLite WAL 继续使用 EXCLUSIVE 锁，防止旧版程序或其他 SQLite 工具绕过协调。但“独占”现在针对配置所有者，不再阻止新版 CLI 向运行中 GUI 发请求。

- GUI 运行时：GUI 是唯一配置及 Keychain 持有者；CLI 自动连接配置目录下的 `management.sock`，在 GUI 的同一个 Core 中执行命令。Unix socket 权限为 0600，父目录 0700，两端核对内核提供的 peer UID；不监听 TCP/HTTP，不落盘请求或密码。
- GUI 关闭时：CLI 取得原有生命周期锁后直接执行。其他直接访问进程仍然互斥；GUI 启动与 CLI 抢占配置时保留锁保护，尚未接管成功会明确报忙，不允许双写。
- GUI 启动窗口：CLI 发现配置忙时短暂重试 IPC 发现，覆盖 GUI 取得锁但尚未发布端点的窗口。旧 GUI 没有端点时返回 CONFIG_BUSY。
- 配置命令共用完整操作锁，覆盖读取、匹配、局部合并、凭据与提交。多个 CLI 客户端和 GUI 保存按操作协调，不会由两个独立缓存分别覆盖配置。JSONL 使用有界队列和异步反压，慢读者不会仅因队列满而丢事件。
- CLI 修改后发出 management-changed，GUI 从同一操作锁内读取连接/文件夹/工作区及版本的完整快照后刷新缓存，并清理旧配置撤销历史。
- GUI 保存携带所读外部版本；CLI 变更后的旧连接表单、工作区表单及导入预览必须重新打开/预览。后台在锁内再检查版本，冲突返回 configuration_changed，不能用旧表单静默覆盖 CLI 修改。

现有数据库会话不会因为修改保存的端点、TLS 或凭据而自动切换，需手动断开后重新连接。CLI 删除发现 GUI 活跃会话时返回 CONNECTION_IN_USE（5）；先在 GUI 断开该连接，再执行删除。管理批次持锁期间 GUI 配置保存可能等待，已有查询并非全部停止。

两端退出都会释放 OS 锁，但锁文件和过期 socket 可以继续存在。新所有者持锁后清理过期 socket；不要手工删除锁文件或覆盖 SQLite 配置来“同步”。GUI 正常退出会先停止接收新请求，再等待当前管理操作完成。

当前在线 IPC 为 Unix 实现，优先验证 macOS；Linux 使用同一实现但尚未实机验证。Windows 保留独立 CLI 和原存储保护，尚未实现命名管道，不能宣称 Windows GUI/CLI 在线共用已完成。help/version/config path/driver list/connection parse 均不依赖配置持有者。

配置与凭据通过共享业务层协调：读取旧凭据、写新凭据、提交 SQLite；可处理错误时回滚配置并补偿凭据，失败返回 RECOVERY_REQUIRED。官方导入通过提交前 hook 协调。SQLite 和系统 Keychain 是不同事务系统，**断电、SIGKILL、abort 发生在两者提交之间仍有崩溃窗口**；V1 不宣称跨资源崩溃原子性，也未写入明文恢复日志。

doctor 检查配置是否能够安全打开、连接计数、锁和注册驱动，不探测写入 Keychain，不验证所有本机客户端或远端服务。doctor 成功不能替代实际 connection test。

## 故障排查

|现象|原因与处理|
|---|---|
|找不到 nicedb-cli|检查安装路径及 PATH，或直接使用 target/release/nicedb-cli|
|CONFIG_BUSY / 退出 5|确认 GUI 和 CLI 均为新版；旧 GUI、其他 CLI 或 SQLite 工具占用时需等待/退出；不要删除锁文件|
|IPC_OUTCOME_UNKNOWN|请求已发送但回复中断，先查询实际状态，不要盲目重试写入|
|CONNECTION_IN_USE|先断开 GUI 的对应会话，再确认删除|
|configuration_changed|关闭旧表单后重新打开；导入需重新预览|
|secure prompt needs a terminal|管道不具备交互 STDIN；改为文件输入加独立密码/口令 STDIN|
|unknown option|检查命令参数表，使用 `--key value`；不要传明文密码参数|
|option conflicts with input field|文件字段与显式选项不同；选择一个来源并消除冲突|
|密码前后空格导致认证失败|键值对密码保留分隔符后全部字符；核对排版空格，使用 JSON 精确表达|
|重复连接被跳过|默认 skip；读取已有 ID，明确需要更新时用 update 策略|
|同名/同端点歧义|查询列表，改为输入精确 ID；不静默修改多条|
|CSV 更新后密码消失|空密码单元格代表删除；保留密码应移除 password 列|
|生产环境更新被拒绝|使用 `--confirm 原连接名称`，保留原保护策略|
|模板/变量字段更新被拒绝|先在 GUI 调整 override 或变量绑定|
|folder root 失败|仅 copy/move 支持此特殊值；update 用 JSON folder:null|
|非空文件夹不能删除|先移动连接并处理子文件夹，没有级联删除|
|TLS_FAILED|核对 CA、证书、主机名和服务端 TLS；不会自动降级|
|Keychain 错误/退出 6|检查系统解锁与凭据授权，确认使用同一系统账户|
|测试超时|检查网络/SSH/Proxy 与 timeout；原生阻塞驱动终止有其限制|
|备份文件已存在|使用新的 .nicedb 路径；不提供覆盖选项|
|恢复后已有项未变化|默认 skip，restore 是合并；不支持官方包 update|
|导入退出 9|部分条目失败，成功项已保留；读取 results 后针对失败项处理|
|RECOVERY_REQUIRED / 退出 8|停止批量重试，保留脱敏结果，人工检查该连接配置与凭据，不公开真实密码|

## 当前限制与验证范围

- 没有额外 GUI、HTTP 服务、第二套配置数据库或后台常驻服务。
- macOS/Linux 新版 GUI 支持本地 IPC 在线共用；旧 GUI 和 Windows 仍受配置占用保护。
- 不提供密码查询、明文凭据导出、任意 SQL 执行、工作区删除或成员编辑。
- 不保证支持所有厂商 URI/JDBC 参数；不支持的参数明确拒绝。
- 文本导入按条目提交；官方逻辑恢复不等同于完整文件系统恢复。
- 不承诺 SQLite 与 Keychain 在不可处理崩溃下的分布式原子性。
- 模板 parse 验证结构与安全检查，不验证示例地址、文件或凭据的真实性。

开发实现的实际检查与未实测边界见 [验证记录](nicedb-cli-validation.md)。源码调用链、存储机制与核心修改原因见 [源码分析](nicedb-cli-source-analysis.md)。本文附带模板的用途和验证方式见 [模板说明](examples/nicedb-cli/README.md)。
