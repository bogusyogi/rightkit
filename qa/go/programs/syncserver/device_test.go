package syncserver_test

import (
	"crypto/ecdh"
	"crypto/ed25519"
	"crypto/mlkem"
	"crypto/rand"
	"crypto/sha256"
	"encoding/binary"
	"encoding/hex"
	"testing"
)

// fields is the protocol's byte layout, as rightkit-vault-sync's codec documents it: a length before every string, and
// plain big endian numbers.
type fields []byte

func (f fields) bytes(b []byte) fields {
	return append(binary.BigEndian.AppendUint64(f, uint64(len(b))), b...)
}
func (f fields) str(s string) fields  { return f.bytes([]byte(s)) }
func (f fields) u64(n uint64) fields  { return binary.BigEndian.AppendUint64(f, n) }
func (f fields) u8(n byte) fields     { return append(f, n) }
func (f fields) sha256() (sum []byte) { s := sha256.Sum256(f); return s[:] }

// device is a client of its own: the server has to verify what it signs.
type device struct {
	id      string
	sign    ed25519.PrivateKey
	signKey []byte
	encKey  []byte // X-Wing: ML-KEM-768, then X25519
}

func newDevice(t *testing.T) device {
	t.Helper()
	signKey, sign, err := ed25519.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	kem, err := mlkem.GenerateKey768()
	if err != nil {
		t.Fatal(err)
	}
	x, err := ecdh.X25519().GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	d := device{sign: sign, signKey: signKey, encKey: append(kem.EncapsulationKey().Bytes(), x.PublicKey().Bytes()...)}
	d.id = hex.EncodeToString(fields(nil).str("rightkit-vault-sync/device-id/2").bytes(d.signKey).bytes(d.encKey).sha256()[:16])
	return d
}

// firstEntry is the entry with which d becomes the first device of account.
func (d device) firstEntry(account string) map[string]any {
	const suite = 2
	zero := make([]byte, 32)
	signed := fields(nil).str("rightkit-vault-sync/roster/2").u64(suite).str(account).u64(1).bytes(zero).u8(1).
		str(d.id).bytes(d.signKey).bytes(d.encKey).str(d.id).u64(0).bytes(zero).u8(0)
	return map[string]any{
		"suite": suite, "account": account, "seq": 1, "prev_hash": hex.EncodeToString(zero), "action": "enroll",
		"device": d.id, "sign_key": hex.EncodeToString(d.signKey), "enc_key": hex.EncodeToString(d.encKey), "signer": d.id,
		"log_seq": 0, "log_link": hex.EncodeToString(zero), "pairing": nil,
		"signature": hex.EncodeToString(ed25519.Sign(d.sign, signed)), "subject_signature": "",
	}
}
