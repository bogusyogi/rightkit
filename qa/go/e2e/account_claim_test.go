package e2e

import (
	"bytes"
	"os"
	"os/exec"
	"testing"
)

// Run the account admission step alone. No sandbox, app or user profile is opened.
func TestEmptyAccountPoolRefusesBeforeStartingTheApp(t *testing.T) {
	const child = "RK_TEST_EMPTY_ACCOUNT_SELECTION"
	if os.Getenv(child) == "1" {
		Configure(Product{AccountsVariable: "RK_TEMP_TEST_ACCOUNTS", TempPrefix: "rk-test-"})
		a := claimAccount(t)
		a.release()
		return
	}
	test, err := os.Executable()
	if err != nil {
		t.Fatal(err)
	}
	t.Setenv(child, "1")
	t.Setenv("RK_TEMP_TEST_ACCOUNTS", " , ")
	t.Setenv("TMPDIR", t.TempDir())
	cmd := exec.Command(test, "-test.run=^TestEmptyAccountPoolRefusesBeforeStartingTheApp$")
	output, err := cmd.CombinedOutput()
	if err == nil || !bytes.Contains(output, []byte("BLOCKED:")) {
		t.Fatalf("the empty pool did not block selection: %v %s", err, output)
	}
}

func TestLeaseIsExclusiveUntilHandleCloses(t *testing.T) {
	name := t.TempDir() + "/occupied.lock"
	lock, err := claimSessionLease(name)
	if err != nil {
		t.Fatal(err)
	}
	defer lock.Close()
	if second, err := claimSessionLease(name); err == nil {
		second.Close()
		t.Fatal("two owners claimed the same account")
	}
	if err := lock.Close(); err != nil {
		t.Fatal(err)
	}
	again, err := claimSessionLease(name)
	if err != nil {
		t.Fatal(err)
	}
	if err := again.Close(); err != nil {
		t.Fatal(err)
	}
}
