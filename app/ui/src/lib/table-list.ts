import type { SessionInfo } from './api';
import { namesOf } from './family';
import type { GridData } from './grid';

export function filterTableList(data: GridData, search: string): GridData {
  const query = search.trim().toLocaleLowerCase();
  if (!query) return data;
  const rows = data.rows.filter((row) => [row[0], row[2]].some((value) => value?.toLocaleLowerCase().includes(query)));
  return { ...data, rows, count: rows.length };
}

export const MYSQL_TABLES_SQL = `SELECT
    TABLE_NAME AS '表名',
    TABLE_COMMENT AS '表注释',
    TABLE_ROWS AS '记录数',
    ENGINE AS '存储引擎',
    ROUND(DATA_LENGTH / 1024 / 1024, 2) AS '数据大小(MB)',
    ROUND(INDEX_LENGTH / 1024 / 1024, 2) AS '索引大小(MB)',
    CREATE_TIME AS '创建时间'
FROM information_schema.TABLES
WHERE TABLE_SCHEMA = DATABASE()
  AND TABLE_TYPE = 'BASE TABLE'
ORDER BY TABLE_NAME;`;

// Metadata estimates only: never scan each user table to calculate COUNT(*).
export function tableListSql(info: SessionInfo): string | null {
  switch (namesOf(info)) {
    case 'mysql':
      return MYSQL_TABLES_SQL;
    case 'postgres':
      if (/cockroach/i.test(info.server.product)) return `SELECT table_name AS "表名", table_schema AS "模式", NULL AS "表注释", NULL AS "记录数", NULL AS "存储引擎", NULL AS "数据大小(MB)", NULL AS "索引大小(MB)", NULL AS "创建时间"
FROM information_schema.tables WHERE table_catalog = current_database() AND table_type = 'BASE TABLE'
  AND table_schema NOT IN ('pg_catalog', 'information_schema', 'crdb_internal', 'pg_extension')
ORDER BY table_name, table_schema;`;
      return `SELECT c.relname AS "表名", n.nspname AS "模式", obj_description(c.oid, 'pg_class') AS "表注释",
    CASE WHEN c.reltuples >= 0 THEN c.reltuples::bigint END AS "记录数", am.amname AS "存储引擎",
    ROUND(pg_table_size(c.oid) / 1048576.0, 2) AS "数据大小(MB)",
    ROUND(pg_indexes_size(c.oid) / 1048576.0, 2) AS "索引大小(MB)", NULL AS "创建时间"
FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace LEFT JOIN pg_am am ON am.oid = c.relam
WHERE c.relkind IN ('r', 'p') AND n.nspname NOT IN ('pg_catalog', 'information_schema')
  AND n.nspname NOT LIKE 'pg_toast%' AND n.nspname NOT LIKE 'pg_temp_%'
ORDER BY c.relname, n.nspname;`;
    case 'sqlite':
      return `SELECT name AS "表名", NULL AS "表注释", NULL AS "记录数", 'SQLite' AS "存储引擎",
    NULL AS "数据大小(MB)", NULL AS "索引大小(MB)", NULL AS "创建时间"
FROM sqlite_schema WHERE type = 'table' AND name NOT GLOB 'sqlite_*' ORDER BY name;`;
    case 'duckdb':
      return `SELECT table_name AS "表名", schema_name AS "模式", comment AS "表注释", estimated_size AS "记录数",
    'DuckDB' AS "存储引擎", NULL AS "数据大小(MB)", NULL AS "索引大小(MB)", NULL AS "创建时间"
FROM duckdb_tables() WHERE database_name = current_database() AND NOT internal ORDER BY table_name, schema_name;`;
    case 'mssql':
      return `SELECT t.name AS [表名], s.name AS [模式], CAST(ep.value AS nvarchar(max)) AS [表注释], ps.n AS [记录数],
    NULL AS [存储引擎], ROUND(ps.data * 8192.0 / 1048576, 2) AS [数据大小(MB)],
    ROUND(ps.idx * 8192.0 / 1048576, 2) AS [索引大小(MB)], t.create_date AS [创建时间]
FROM sys.tables t JOIN sys.schemas s ON s.schema_id = t.schema_id
LEFT JOIN sys.extended_properties ep ON ep.class = 1 AND ep.major_id = t.object_id AND ep.minor_id = 0 AND ep.name = 'MS_Description'
LEFT JOIN (SELECT object_id, SUM(CASE WHEN index_id IN (0, 1) THEN row_count END) AS n,
    SUM(CASE WHEN index_id IN (0, 1) THEN used_page_count ELSE 0 END) AS data,
    SUM(CASE WHEN index_id > 1 THEN used_page_count ELSE 0 END) AS idx FROM sys.dm_db_partition_stats GROUP BY object_id) ps ON ps.object_id = t.object_id
WHERE t.is_ms_shipped = 0 ORDER BY t.name, s.name;`;
    case 'clickhouse':
      return `SELECT name AS "表名", comment AS "表注释", total_rows AS "记录数", engine AS "存储引擎",
    ROUND(total_bytes / 1048576.0, 2) AS "数据大小(MB)", NULL AS "索引大小(MB)", NULL AS "创建时间"
FROM system.tables WHERE database = currentDatabase() AND engine NOT IN ('View', 'MaterializedView', 'LiveView', 'WindowView') ORDER BY name;`;
    case 'oracle':
      return `SELECT t.table_name AS "表名", t.owner AS "模式", c.comments AS "表注释", t.num_rows AS "记录数",
    NULL AS "存储引擎", NULL AS "数据大小(MB)", NULL AS "索引大小(MB)", o.created AS "创建时间"
FROM all_tables t LEFT JOIN all_tab_comments c ON c.owner = t.owner AND c.table_name = t.table_name
LEFT JOIN all_objects o ON o.owner = t.owner AND o.object_name = t.table_name AND o.object_type = 'TABLE' AND o.subobject_name IS NULL
WHERE t.owner IN (SELECT username FROM all_users WHERE oracle_maintained = 'N' OR username = USER)
  AND NOT EXISTS (SELECT 1 FROM all_mviews v WHERE v.owner = t.owner AND v.mview_name = t.table_name)
ORDER BY t.table_name, t.owner`;
    case 'firebird':
      return `SELECT TRIM(RDB$RELATION_NAME) AS "表名", RDB$DESCRIPTION AS "表注释", CAST(NULL AS BIGINT) AS "记录数",
    CAST('Firebird' AS VARCHAR(16)) AS "存储引擎", CAST(NULL AS BIGINT) AS "数据大小(MB)",
    CAST(NULL AS BIGINT) AS "索引大小(MB)", CAST(NULL AS TIMESTAMP) AS "创建时间"
FROM RDB$RELATIONS WHERE COALESCE(RDB$SYSTEM_FLAG, 0) = 0 AND RDB$VIEW_BLR IS NULL ORDER BY RDB$RELATION_NAME;`;
    case 'hana':
      return `SELECT t.TABLE_NAME AS "表名", t.SCHEMA_NAME AS "模式", t.COMMENTS AS "表注释", m.RECORD_COUNT AS "记录数",
    t.TABLE_TYPE AS "存储引擎",
    NULL AS "数据大小(MB)", NULL AS "索引大小(MB)", t.CREATE_TIME AS "创建时间"
FROM SYS.TABLES t LEFT JOIN SYS.M_TABLES m ON m.SCHEMA_NAME = t.SCHEMA_NAME AND m.TABLE_NAME = t.TABLE_NAME
WHERE t.IS_SYSTEM_TABLE = 'FALSE' AND t.SCHEMA_NAME IN (
    SELECT SCHEMA_NAME FROM SYS.SCHEMAS WHERE SCHEMA_OWNER <> 'SYS'
    AND SCHEMA_OWNER NOT LIKE '\\_SYS%' ESCAPE '\\' AND SCHEMA_NAME NOT LIKE '\\_SYS%' ESCAPE '\\'
    AND SCHEMA_NAME NOT LIKE '\\_SAP%' ESCAPE '\\')
ORDER BY t.TABLE_NAME, t.SCHEMA_NAME;`;
    case 'db2':
      return `SELECT TABNAME AS "表名", TABSCHEMA AS "模式", REMARKS AS "表注释", CASE WHEN CARD >= 0 THEN CARD END AS "记录数",
    CAST(NULL AS VARCHAR(128)) AS "存储引擎", CAST(NULL AS DECIMAL(20, 2)) AS "数据大小(MB)",
    CAST(NULL AS DECIMAL(20, 2)) AS "索引大小(MB)", CREATE_TIME AS "创建时间"
FROM SYSCAT.TABLES WHERE TYPE = 'T' AND TABSCHEMA NOT LIKE 'SYS%' ORDER BY TABNAME, TABSCHEMA;`;
    // Use driver metadata for CQL, DynamoDB and generic ODBC, whose catalog APIs differ.
    default:
      return null;
  }
}
