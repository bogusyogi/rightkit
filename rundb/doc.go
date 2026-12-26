// Package rundb is what Gate and Legion share below their own tables: the event
// record, redaction, the journal, the reading of append-only files, and the
// question whether a process is gone. It opens no database and imports no
// SQLite; package rundb/store does. It knows nothing about either product. The
// rules are in GATE-LEGION-TELEMETRY-SPEC.md, section A9.
package rundb

// Version is the version of this module's rules. Both products print it.
const Version = "0.2.0"
