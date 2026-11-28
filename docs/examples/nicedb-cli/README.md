# NiceDB CLI 输入模板

完整命令、协议和安全说明见 [使用手册](../../nicedb-cli.md)。以下文件均为演示配置；所有 EXAMPLE_* 密码都是占位值。域名、文档保留 IP 地址和 `/absolute/path/...` 需按实际环境替换，不能用于验证远端连接可用性。

|文件|用途|记录数|
|---|---|---|
|[connections.json](connections.json)|JSON 数组，MySQL 平面字段与 SQLite 原生 target|2|
|[connections.csv](connections.csv)|CSV 列名、带空格密码、多个驱动|3|
|[five-lines.txt](five-lines.txt)|五行格式，IPv4 与 IPv6|2|
|[bilingual.txt](bilingual.txt)|中文和英文键值对|2|
|[uri-jdbc.txt](uri-jdbc.txt)|标准 URI、百分号编码、MySQL/SQL Server JDBC|4|
|[mixed.txt](mixed.txt)|五行、URI、键值对混合批次|3|
|[mysql-ssh-tls.json](mysql-ssh-tls.json)|TLS、CA、客户端证书、SSH 私钥、Proxy 与凭据槽|1|
|[native-targets.json](native-targets.json)|10 种原生 target；含 LibSQL、DynamoDB、ODBC|10|
|[patch.json](patch.json)|既有网络连接的局部更新补丁|不能单独创建|

从仓库根目录进行不落库的本地结构校验：

```bash
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/connections.json --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/connections.csv --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/five-lines.txt --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/bilingual.txt --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/uri-jdbc.txt --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/mixed.txt --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/mysql-ssh-tls.json --json
./target/release/nicedb-cli connection parse --file docs/examples/nicedb-cli/native-targets.json --json
```

parse 成功只代表当前 CLI 接受结构，不测试网络、证书路径、私钥或本机驱动运行依赖。输出不应包含密码值。

导入前复制模板并修改配置，再预览。macOS/Linux 上的新版 GUI 可保持运行，CLI 自动转发并触发连接树刷新：

```bash
nicedb-cli connection import --file my-connections.json --group '测试环境' --dry-run --json
nicedb-cli connection import --file my-connections.json --group '测试环境' --conflict skip --jsonl
```

`patch.json` 缺少新连接所需驱动和端点，只能用于既有连接的 update；修改前确认真实 ID 和目标驱动字段：

```bash
nicedb-cli connection update --id CONNECTION_ID --file docs/examples/nicedb-cli/patch.json --json
```

不要把示例密码用于真实账户。保存真实凭据的源文件由调用方保护权限并清理；交互使用建议优先 `--password-prompt`，自动化可通过可信密码管理器向 STDIN 提供。CSV 更新时，空 password 单元格表示删除密码槽；要保留原密码，应移除整列。
