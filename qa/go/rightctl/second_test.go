package rightctl

import "testing"

func TestASecondStartReportsItsExitCode(t *testing.T) {
	if code, err := secondCode([]byte(`{"second":{"code":3},"pid":7,"running":true}`)); err != nil || code != 3 {
		t.Fatalf("code %d, %v", code, err)
	}
	for _, answer := range []string{
		`{"second":{"code":0},"pid":7,"running":false}`,
		`{"second":{"code":null},"pid":7,"running":true}`,
		`{}`,
		`no`,
	} {
		if _, err := secondCode([]byte(answer)); err == nil {
			t.Errorf("%s was accepted", answer)
		}
	}
}
