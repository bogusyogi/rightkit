import { DatabaseSync, type StatementSync } from 'node:sqlite';

/**
 * A D1Database-compatible adapter over Node's built-in node:sqlite. It implements exactly the calls the Worker makes:
 * `prepare`, `bind`, `first`, `all`, `run` and `batch`. A batch is one transaction: every statement runs, in order, and
 * the first failure rolls all of them back. Statements run synchronously, so no other request can interleave inside a
 * batch, the same guarantee D1 gives per database. Parameters are the Worker's numbered `?N` placeholders, bound by index.
 */

/** A value the Worker binds. Booleans become 0/1, an ArrayBuffer becomes a BLOB, undefined becomes NULL. */
export type BindValue = string | number | bigint | boolean | null | undefined | ArrayBuffer | Uint8Array;

/** A value as SQLite receives it. */
export type SqlValue = string | number | bigint | Uint8Array | null;

/** The result shape the Worker reads: `results` and `meta.changes`. */
export interface SqlResult<T> {
  results: T[];
  success: true;
  meta: {
    changes: number;
    last_row_id: number;
    duration: number;
    rows_read: number;
    rows_written: number;
    size_after: number;
    changed_db: boolean;
  };
}

/** Statements that return rows: a SELECT, or any statement with a RETURNING clause. */
const RETURNS_ROWS = /^\s*(?:SELECT|WITH|VALUES)\b|\bRETURNING\b/i;
const NUMBERED_PARAM = /\?(\d+)/g;
const STATEMENT_CACHE_LIMIT = 512;

function sqlValue(v: BindValue): SqlValue {
  if (v === undefined || v === null) return null;
  if (typeof v === 'number') {
    if (!Number.isFinite(v)) throw new TypeError('a non-finite number cannot be bound');
    return v;
  }
  if (typeof v === 'string' || typeof v === 'bigint') return v;
  if (typeof v === 'boolean') return v ? 1 : 0;
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  return v;
}

/** The values for one statement: the first N, where N is its highest `?N`. Missing values are an error. */
function bindFor(sql: string, values: readonly SqlValue[]): SqlValue[] {
  let needed = 0;
  for (const m of sql.matchAll(NUMBERED_PARAM)) needed = Math.max(needed, Number(m[1]));
  if (needed === 0) return [...values];
  if (needed > values.length) throw new RangeError('a statement was run with fewer bound values than it names');
  return values.slice(0, needed);
}

function sqlResult(results: Record<string, unknown>[], changes: number, lastRowId: number): SqlResult<Record<string, unknown>> {
  return {
    results,
    success: true,
    meta: {
      changes,
      last_row_id: lastRowId,
      duration: 0,
      rows_read: 0,
      rows_written: changes,
      size_after: 0,
      changed_db: changes > 0,
    },
  };
}

/** A prepared statement bound to one database. `bind` returns a new statement, as D1 does. */
export class SqliteStatement {
  constructor(
    readonly owner: SqliteD1,
    readonly sql: string,
    readonly values: readonly SqlValue[],
  ) {}

  bind(...values: BindValue[]): SqliteStatement {
    return new SqliteStatement(this.owner, this.sql, values.map(sqlValue));
  }

  /** The first row (or its one column, when `column` is given), or null when there is none. */
  async first<T = Record<string, unknown>>(column?: string): Promise<T | null> {
    const row = this.owner.execute(this.sql, this.values).results[0];
    if (row === undefined) return null;
    if (column !== undefined) return (row[column] ?? null) as T | null;
    return row as T;
  }

  /** Every row. */
  async all<T = Record<string, unknown>>(): Promise<SqlResult<T>> {
    return this.owner.execute(this.sql, this.values) as unknown as SqlResult<T>;
  }

  /** Runs the statement for its effect; `meta.changes` counts the rows it changed. */
  async run<T = Record<string, unknown>>(): Promise<SqlResult<T>> {
    return this.owner.execute(this.sql, this.values) as unknown as SqlResult<T>;
  }
}

/** One SQLite database file, presented as a D1 binding. */
export class SqliteD1 {
  /** The connection. The migration runner and tests use it; the Worker never receives it. */
  readonly raw: DatabaseSync;
  private readonly cache = new Map<string, StatementSync>();
  private inBatch = false;

  constructor(path: string) {
    this.raw = new DatabaseSync(path);
    this.raw.exec('PRAGMA journal_mode = WAL');
    this.raw.exec('PRAGMA busy_timeout = 5000');
  }

  /** D1 `prepare`. */
  prepare(sql: string): SqliteStatement {
    return new SqliteStatement(this, sql, []);
  }

  /**
   * D1 `batch`: one transaction. Statements run in order and each sees the effects of the ones before it. A failure
   * anywhere rolls the whole batch back and rejects.
   */
  async batch(statements: readonly SqliteStatement[]): Promise<SqlResult<Record<string, unknown>>[]> {
    for (const s of statements) {
      if (s.owner !== this) throw new Error('a batch statement belongs to another database');
    }
    if (this.inBatch) throw new Error('a batch cannot start inside another batch');
    this.inBatch = true;
    try {
      this.raw.exec('BEGIN IMMEDIATE');
      const out = statements.map((s) => this.execute(s.sql, s.values));
      this.raw.exec('COMMIT');
      return out;
    } catch (e) {
      this.rollback();
      throw e;
    } finally {
      this.inBatch = false;
    }
  }

  /** Runs one statement synchronously. Rows come back for SELECT and for any RETURNING clause. */
  execute(sql: string, values: readonly SqlValue[]): SqlResult<Record<string, unknown>> {
    const stmt = this.statementFor(sql);
    const args = bindFor(sql, values);
    if (RETURNS_ROWS.test(sql)) {
      const rows = stmt.all(...args);
      return sqlResult(rows, rows.length, 0);
    }
    const info = stmt.run(...args);
    return sqlResult([], Number(info.changes), Number(info.lastInsertRowid));
  }

  /** Runs a script with no bindings. Used by the migration runner. */
  execScript(sql: string): void {
    this.raw.exec(sql);
  }

  /** The binding as the Worker's `D1Database` type. */
  asD1(): D1Database {
    return this as unknown as D1Database;
  }

  close(): void {
    this.raw.close();
  }

  private statementFor(sql: string): StatementSync {
    const hit = this.cache.get(sql);
    if (hit) return hit;
    const stmt = this.raw.prepare(sql);
    if (this.cache.size < STATEMENT_CACHE_LIMIT) this.cache.set(sql, stmt);
    return stmt;
  }

  private rollback(): void {
    try {
      this.raw.exec('ROLLBACK');
    } catch {
      // No transaction was open (BEGIN itself failed): nothing to undo.
    }
  }
}
