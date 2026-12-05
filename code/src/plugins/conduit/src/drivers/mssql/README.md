# Conduit: SQL Server driver

Conduit's Microsoft SQL Server (and Azure SQL) driver, on `tiberius` with
TLS through rustls (ring provider; no OpenSSL).

## URLs

```
sqlserver://user:password@host:1433/dbname?trustServerCertificate=true
mssql://…                                     the same
sqlserver://user:password@host\SQLEXPRESS/db  a named instance
sqlserver://user:password@host?instance=SQLEXPRESS&database=db
```

| Parameter | Meaning | Default |
| --------- | ------- | ------- |
| `encrypt` | `true` (everything, or fail), `false` (the login only), `strict` (TDS 8.0), `disable` (nothing) | everything when the server supports it |
| `trustServerCertificate` (`trust_server_certificate`) | accept any certificate | `false` |
| `trustServerCertificateCA` | a CA certificate file to trust | the system roots |
| `hostNameInCertificate` | the name the certificate must carry | the host |
| `instance` (`instanceName`) | a named instance (its port comes from the SQL Browser service) | |
| `database` (`databaseName`) | the database, when not in the path | the login's default |
| `applicationName` (`app`) | shown in `sys.dm_exec_sessions` | `Conduit` |

SQL Server authentication only (user and password); Windows (integrated)
and Azure AD logins are not supported. Azure SQL's gateway redirect is
followed.

## Running statements

Each statement is sent as a T-SQL batch on one session connection, so `USE`,
`SET`, `#temp` tables and open transactions carry from one statement to the
next. A session idle for a minute is checked first and reopened if the
server closed it. Stopping a run drops its connection: the next statement
opens a new session (session state is lost).

| Type | Value |
| ---- | ----- |
| `tinyint` (unsigned), `smallint`, `int`, `bigint` | integer |
| `real`, `float` | float |
| `decimal`, `numeric`, `money`, `smallmoney` | exact decimal (text; money with four decimals) |
| `bit` | boolean |
| `binary`, `varbinary`, `image` | bytes |
| `date`, `time`, `datetime`, `datetime2`, `smalldatetime`, `datetimeoffset` | text (`2024-01-02 03:04:05.123`, offsets as `+01:00`) |
| `uniqueidentifier` | text, uppercase |
| anything else (strings, `xml`, `sql_variant`) | text |

Every result set of a batch (a procedure's, `sp_help`'s) is its own table,
its columns carrying their type (`nvarchar`, `datetime2`). A batch without
any shows `3 rows affected` (the session's `@@ROWCOUNT`). Errors read like
`sqlcmd`'s: `Msg 208, Level 16, State 1, Line 1: Invalid object name 'x'.`

Past the row limit, rows are read and dropped (the table is marked
truncated): the rest of the batch still runs and later result sets still
show.

## Sidebar

```
app                      database (system ones last, marked "system")
└─ dbo                   schemas holding objects (dbo always)
   ├─ Tables
   │  └─ users           1200 rows
   │     ├─ Columns      nvarchar(80) · PK · not null · identity
   │     └─ Indexes      nonclustered unique (email)
   ├─ Views
   │  └─ active_users    → its columns
   ├─ Procedures
   └─ Functions
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| database | | Use |
| table | `SELECT TOP 100 * FROM [db].[schema].[t]` | Count rows, Columns (`INFORMATION_SCHEMA.COLUMNS`), Indexes (`sp_helpindex`), Describe (`sp_help`) |
| view | the same | Count rows, Columns, DDL (`sp_helptext`) |
| procedure, function | `sp_helptext` | DDL |

The sidebar and completions use a second connection, so they never wait
behind a running statement.

## Completions

Databases, then the connection's database's schemas, tables and views,
procedures and functions, and columns (`users.email nvarchar`); 5000 at most.

## Notes

- `PRINT` and other informational messages are not shown: `tiberius` reads
  them but does not pass them on.
- Statements are split on `;` and at lines holding only `GO`, keeping a
  `CREATE PROCEDURE / FUNCTION / TRIGGER … BEGIN …; END` body whole; a batch
  without `;`s runs as one statement, and `:DB!` sends input unsplit.
- The rustls `ring` provider is installed as the process default when a TLS
  connection opens (if none is installed yet): `tiberius` only uses the
  default (or else `aws-lc-rs`).
