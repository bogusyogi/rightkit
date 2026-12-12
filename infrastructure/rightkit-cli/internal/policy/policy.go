// Package policy is the one place the suite's shared build settings live.
//
// Everything here is common to every application. An application never copies
// it: the generator reads it and writes the application's gate.json,
// rust-toolchain.toml and CI workflow. RustRight's gate-standard is what holds
// applications to the standard; this table is only what the generator writes,
// and RightKit's own tests hold the two together (generated reference apps
// must pass gate-standard built from Gate.Commit).
package policy

import (
	_ "embed"
	"encoding/json"
)

//go:embed policy.json
var raw []byte

type Pin struct {
	Program string `json:"program"`
	Sha256  string `json:"sha256"`
}

type Policy struct {
	Policy int `json:"policy"`
	Rust   struct {
		Toolchain  string   `json:"toolchain"`
		Components []string `json:"components"`
	} `json:"rust"`
	Gate struct {
		Repository string `json:"repository"`
		Commit     string `json:"commit"`
		Source     string `json:"source"`
	} `json:"gate"`
	RightKit struct {
		Repository string `json:"repository"`
		Source     string `json:"source"`
	} `json:"rightkit"`
	Go      string `json:"go"`
	Actions struct {
		Checkout string `json:"checkout"`
		SetupGo  string `json:"setup_go"`
		Cache    string `json:"cache"`
	} `json:"actions"`
	CI struct {
		Workflow       string            `json:"workflow"`
		Ref            string            `json:"ref"`
		Systems        []string          `json:"systems"`
		Runners        map[string]string `json:"runners"`
		TimeoutMinutes int               `json:"timeout_minutes"`
	} `json:"ci"`
	Signer map[string]Pin `json:"signer"`
}

// Default is the policy compiled into this RightKit.
func Default() Policy {
	var p Policy
	if err := json.Unmarshal(raw, &p); err != nil {
		panic("rightkit: embedded policy.json is not valid: " + err.Error())
	}
	return p
}
