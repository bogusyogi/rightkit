package vaultscreen

import "testing"

func TestANoticeChecksTheWholeNumber(t *testing.T) {
	want, err := expectedNotice("{count} items ready", 10)
	if err != nil {
		t.Fatal(err)
	}
	if !reports("10 items ready to import", want) {
		t.Fatal("the number was not found")
	}
	if reports("110 items ready", want) || reports("1 items ready", want) {
		t.Fatal("part of another number passed")
	}
	if _, err := expectedNotice("items ready", 10); err == nil {
		t.Fatal("a notice without a number passed")
	}
}
