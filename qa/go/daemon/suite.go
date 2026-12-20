package daemon

import (
	"encoding/json"
	"errors"
	"io/fs"
	"os"
	"path/filepath"
	"time"
)

// Directory names of the per-user suite root (rightkit-roots suite.rs).
const (
	suiteDirName  = "Orthic Labs"
	sharedDirName = "shared"
)

// Suite is the suite root the discovery records live under: <root>/runtime/<service>/service.json.
type Suite struct {
	root string
}

// SuiteAt is Suite::at: an explicit root, made absolute.
func SuiteAt(root string) (Suite, error) {
	abs, err := filepath.Abs(root)
	if err != nil {
		return Suite{}, err
	}
	return Suite{root: abs}, nil
}

// PerUserDefault is Suite::per_user_default: <per-user base>/Orthic Labs/shared, where the base
// comes from the account (the process token on Windows, the account database elsewhere), never
// from an environment override. macOS: ~/Library/Application Support; Linux: ~/.local/share;
// Windows: <profile>\AppData\Local.
func PerUserDefault() (Suite, error) {
	base, err := platformDefaultBase()
	if err != nil {
		return Suite{}, err
	}
	return SuiteAt(filepath.Join(base, suiteDirName, sharedDirName))
}

// Root is the suite root directory.
func (s Suite) Root() string { return s.root }

// ServiceDir is <suite>/runtime/<service>.
func (s Suite) ServiceDir(service string) string {
	return filepath.Join(s.root, "runtime", service)
}

// RecordPath is <suite>/runtime/<service>/service.json.
func (s Suite) RecordPath(service string) string {
	return filepath.Join(s.ServiceDir(service), "service.json")
}

// ServiceRecord is service.json: where and what the host of a service is.
type ServiceRecord struct {
	ProtocolMajor uint32 `json:"protocol_major"`
	ProtocolMinor uint32 `json:"protocol_minor"`
	Service       string `json:"service,omitempty"`
	Role          string `json:"role"`
	// Rank defaults to 255 (RANK_UNKNOWN) when the writer gave none.
	Rank uint8  `json:"rank"`
	PID  uint32 `json:"pid"`
	// Endpoint is a Unix socket path or a named-pipe name.
	Endpoint      string `json:"endpoint"`
	Version       string `json:"version,omitempty"`
	StartedMS     uint64 `json:"started_ms,omitempty"`
	EngineVersion string `json:"engine_version,omitempty"`
	HeartbeatMS   uint64 `json:"heartbeat_ms,omitempty"`
	State         string `json:"state,omitempty"`
}

// rankUnknown is RANK_UNKNOWN.
const rankUnknown = 255

// ParseRecord reads a service.json body. A body that is not a record (a required field missing
// or mistyped: protocol_major, protocol_minor, role, pid, endpoint) is (nil, nil), as the Rust
// reader treats an unparseable file as absent.
func ParseRecord(body []byte) *ServiceRecord {
	var raw struct {
		ProtocolMajor *uint32 `json:"protocol_major"`
		ProtocolMinor *uint32 `json:"protocol_minor"`
		Service       string  `json:"service"`
		Role          *string `json:"role"`
		Rank          *uint8  `json:"rank"`
		PID           *uint32 `json:"pid"`
		Endpoint      *string `json:"endpoint"`
		Version       string  `json:"version"`
		StartedMS     uint64  `json:"started_ms"`
		EngineVersion string  `json:"engine_version"`
		HeartbeatMS   uint64  `json:"heartbeat_ms"`
		State         string  `json:"state"`
	}
	if json.Unmarshal(body, &raw) != nil {
		return nil
	}
	if raw.ProtocolMajor == nil || raw.ProtocolMinor == nil || raw.Role == nil || raw.PID == nil || raw.Endpoint == nil {
		return nil
	}
	r := &ServiceRecord{
		ProtocolMajor: *raw.ProtocolMajor,
		ProtocolMinor: *raw.ProtocolMinor,
		Service:       raw.Service,
		Role:          *raw.Role,
		Rank:          rankUnknown,
		PID:           *raw.PID,
		Endpoint:      *raw.Endpoint,
		Version:       raw.Version,
		StartedMS:     raw.StartedMS,
		EngineVersion: raw.EngineVersion,
		HeartbeatMS:   raw.HeartbeatMS,
		State:         raw.State,
	}
	if raw.Rank != nil {
		r.Rank = *raw.Rank
	}
	return r
}

// ReadRecord is try_read_record: (nil, nil) when there is no service.json or it holds no record;
// an error when it could not be read right now (treat as "try again", never as "no service").
// A refused open (Windows access denied while the file is being replaced) is retried briefly.
func ReadRecord(suite Suite, service string) (*ServiceRecord, error) {
	path := suite.RecordPath(service)
	deadline := time.Now().Add(time.Second)
	for {
		body, err := os.ReadFile(path)
		if err == nil {
			return ParseRecord(body), nil
		}
		if errors.Is(err, fs.ErrNotExist) {
			return nil, nil
		}
		if errors.Is(err, fs.ErrPermission) && time.Now().Before(deadline) {
			time.Sleep(10 * time.Millisecond)
			continue
		}
		return nil, err
	}
}
