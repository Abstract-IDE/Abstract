# Conduit: MySQL / MariaDB driver

Conduit's MySQL and MariaDB driver, on `mysql_async` with TLS through rustls
(ring provider; no OpenSSL).

## URLs

```
mysql://user:password@host:3306/dbname?ssl-mode=preferred
mariadb://…                                   the same
mysql://root@localhost?socket=/run/mysqld/mysqld.sock
```

| Parameter | Meaning | Default |
| --------- | ------- | ------- |
| `ssl-mode` (`ssl_mode`, `sslmode`) | `disabled`, `preferred`, `required`, `verify_ca`, `verify_identity` (libpq's `disable`/`prefer`/`require`/`verify-ca`/`verify-full` too) | `preferred` (`disabled` over a socket) |
| `ssl-ca` (`ssl_ca`, `sslrootcert`) | extra CA certificate (PEM) | the Mozilla roots |
| `socket` | a Unix socket instead of TCP | |
| `database` | the default database, when not in the path | |

TLS like the `mysql` client: `preferred` encrypts when the server offers TLS
and falls back to plain text when it does not; `preferred` and `required`
don't check the certificate; `verify_ca` checks the chain, `verify_identity`
the chain and the host name. Client certificates are not supported.

## Running statements

Statements run on one session connection, so `USE`, `SET @x`, temporary
tables and open transactions carry from one statement to the next. A
session idle for a minute is pinged first and reopened if the server closed
it. Stopping a run drops its connection: the next statement opens a new
session (session state is lost).

Values arrive in the text protocol and are read by the column's type:

| Type | Value |
| ---- | ----- |
| `TINYINT` … `BIGINT`, `YEAR` (`UNSIGNED` too) | integer |
| `FLOAT`, `DOUBLE` | float |
| `DECIMAL` | exact decimal (text) |
| `BIT(1)` | boolean; wider `BIT` an unsigned integer |
| `JSON` (MySQL) | JSON (MariaDB's `JSON` is `LONGTEXT`: text) |
| `BINARY`, `VARBINARY`, `BLOB`s, `GEOMETRY`, `VECTOR` | bytes |
| anything else (strings, dates, times, `ENUM`, `SET`) | text, as the server prints it |

Columns carry their type (`INT UNSIGNED`, `VARCHAR`, `DATETIME`). A
statement can return several result sets (`CALL`): each is its own table.
Statements without rows show `3 rows affected, last insert id 7 (Records: 3
Duplicates: 0  Warnings: 0)`. Warnings arrive as notices, one per row of
`SHOW WARNINGS` (`Warning 1292: Truncated incorrect INTEGER value…`).

Past the row limit, rows are read and dropped (the table is marked
truncated): the session stays usable and later result sets still show.

## Sidebar

```
app                      database (system ones last, marked "system")
├─ Tables
│  └─ users              InnoDB · ~1200 rows
│     ├─ Columns         int unsigned · not null · PRI · auto_increment
│     ├─ Indexes         unique BTREE (email)
│     └─ Foreign keys    (user_id) → app.users(id)
├─ Views
│  └─ active_users       → its columns
├─ Procedures            returns …
├─ Functions
└─ Triggers              BEFORE INSERT ON users
```

| Node | `<CR>` | Actions |
| ---- | ------ | ------- |
| database | | Use, Table sizes |
| table | ``SELECT * FROM `db`.`t` LIMIT 100`` | Count rows, Columns (`SHOW FULL COLUMNS`), Indexes (`SHOW INDEX`), Foreign keys, DDL (`SHOW CREATE TABLE`) |
| view | the same | Count rows, Columns, DDL (`SHOW CREATE VIEW`) |
| procedure, function, trigger | `SHOW CREATE …` | DDL |

The sidebar and completions read `information_schema` on a small pool of
their own connections (none kept while idle), so they never wait behind a
running statement.

## Completions

Databases, tables and views, procedures and functions, then columns
(`users.email varchar(80)`); the connection's database first, system
databases' objects left out, 5000 at most.

## Notes

- Statements are split on `;`, keeping a `CREATE PROCEDURE / FUNCTION /
  TRIGGER … BEGIN …; END` body whole; `DELIMITER` is not understood (it isn't
  needed), and `:DB!` sends input unsplit.
- The rustls `ring` provider is installed as the process default when a TLS
  connection opens (if none is installed yet): `mysql_async` only uses the
  default.
