package e2e

import (
	"database/sql"
	"path/filepath"
	"strings"
	"testing"
)

func sqliteDSN(path, mode string) (string, error) {
	abs, err := filepath.Abs(path)
	if err != nil {
		return "", err
	}
	slashed := filepath.ToSlash(abs)
	if !strings.HasPrefix(slashed, "/") {
		slashed = "/" + slashed
	}
	escaped := strings.NewReplacer("%", "%25", " ", "%20", "?", "%3f", "#", "%23").Replace(slashed)
	return "file://" + escaped + "?mode=" + mode + "&_pragma=busy_timeout(5000)", nil
}

func OpenSQLite(t testing.TB, driver, path, mode string) (*sql.DB, error) {
	t.Helper()
	dsn, err := sqliteDSN(path, mode)
	if err != nil {
		return nil, err
	}
	db, err := sql.Open(driver, dsn)
	if err != nil {
		return nil, err
	}
	db.SetMaxOpenConns(1)
	db.SetMaxIdleConns(1)
	db.SetConnMaxLifetime(0)
	if err := db.Ping(); err != nil {
		_ = db.Close()
		return nil, err
	}
	t.Cleanup(func() { _ = db.Close() })
	return db, nil
}
