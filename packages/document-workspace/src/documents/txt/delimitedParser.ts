/** Reads CSV or TSV text into rows. Read-only: the source text is never rewritten. Handles quoted
 *  fields, doubled quotes inside quotes, and line breaks inside quoted fields. */

export interface DelimitedTable {
  /** First row, used as column names. Empty when the file has no rows. */
  header: string[];
  /** Every row after the first, in file order. */
  rows: string[][];
  /** True when the row limit stopped the read before the end of the file. */
  truncated: boolean;
}

export const MAX_TABLE_ROWS = 1_000_000;
/** Columns beyond this are not shown; the table says so. */
export const MAX_TABLE_COLUMNS = 200;

export function parseDelimited(text: string, delimiter: string, maxRows: number): DelimitedTable {
  const records: string[][] = [];
  let record: string[] = [];
  let field = "";
  let inQuotes = false;
  let truncated = false;
  const length = text.length;
  let i = 0;

  const endRecord = (): boolean => {
    record.push(field);
    field = "";
    // Blank lines carry no data; skip them rather than showing empty rows.
    if (!(record.length === 1 && record[0] === "")) records.push(record);
    record = [];
    return records.length > maxRows;
  };

  while (i < length) {
    const ch = text.charAt(i);
    if (inQuotes) {
      if (ch === '"') {
        if (text.charAt(i + 1) === '"') {
          field += '"';
          i += 2;
          continue;
        }
        inQuotes = false;
        i += 1;
        continue;
      }
      field += ch;
      i += 1;
      continue;
    }
    if (ch === '"' && field.length === 0) {
      inQuotes = true;
      i += 1;
      continue;
    }
    if (ch === delimiter) {
      record.push(field);
      field = "";
      i += 1;
      continue;
    }
    if (ch === "\r" || ch === "\n") {
      const stop = endRecord();
      i += ch === "\r" && text.charAt(i + 1) === "\n" ? 2 : 1;
      if (stop) {
        truncated = i < length;
        break;
      }
      continue;
    }
    field += ch;
    i += 1;
  }

  if (!truncated && (field.length > 0 || record.length > 0)) endRecord();

  const [header = [], ...rows] = records;
  return { header, rows, truncated };
}

/** Text shown for one cell: line breaks become a visible marker so every row keeps one line. */
export function cellDisplay(value: string): string {
  return value.replace(/\r\n|\r|\n/g, "\u21b5");
}
