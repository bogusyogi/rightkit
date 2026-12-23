// A minimal stored (uncompressed) ZIP writer for tests whose ZIP the product reads in process: local header, CRC32,
// sizes and local offset per member, then the central directory.
import zlib from "node:zlib";

/** `files` is `{ name: bytes }` in the given order; `modes` sets a member's Unix mode (default: regular file 0644). */
export function storedZip(files, modes = {}) {
  const locals = [], rows = [];
  let offset = 0;
  for (const [name, data] of Object.entries(files)) {
    const bytes = Buffer.from(data), filename = Buffer.from(name), crc = zlib.crc32(bytes);
    const local = Buffer.alloc(30), row = Buffer.alloc(46);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(bytes.length, 18); local.writeUInt32LE(bytes.length, 22); local.writeUInt16LE(filename.length, 26);
    row.writeUInt32LE(0x02014b50, 0); row.writeUInt16LE(3 << 8, 4); row.writeUInt16LE(20, 6); row.writeUInt32LE(crc, 16);
    row.writeUInt32LE(bytes.length, 20); row.writeUInt32LE(bytes.length, 24); row.writeUInt16LE(filename.length, 28);
    row.writeUInt32LE(((modes[name] ?? 0x81a4) << 16) >>> 0, 38); row.writeUInt32LE(offset, 42);
    locals.push(local, filename, bytes);
    rows.push(row, filename);
    offset += local.length + filename.length + bytes.length;
  }
  const directory = Buffer.concat(rows), end = Buffer.alloc(22), count = Object.keys(files).length;
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(count, 8); end.writeUInt16LE(count, 10);
  end.writeUInt32LE(directory.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}
