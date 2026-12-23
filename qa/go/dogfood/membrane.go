package dogfood

import (
	"encoding/json"
	"fmt"
	"sort"
	"strings"
)

type Verdict struct {
	Result      string
	Reason      string
	Witness     string
	Disposition string
	Binary      any
}

func MembraneBlocked(reason string) Verdict {
	return Verdict{Result: "BLOCKED", Reason: reason}
}

func MembraneBindingVerdict(status int, body []byte) Verdict {
	if status != 200 {
		return MembraneBlocked(fmt.Sprintf(product.Membrane.Unanswered, status, body))
	}
	var metrics map[string]any
	if err := json.Unmarshal(body, &metrics); err != nil {
		return MembraneBlocked(fmt.Sprintf(product.Membrane.NotJSON, err))
	}
	binding, isObject := metrics[product.Membrane.Field].(map[string]any)
	bound, boundIsBool := false, false
	if isObject {
		bound, boundIsBool = binding["bound"].(bool)
	}
	if !isObject || !boundIsBool {
		return Verdict{Result: "FAIL", Reason: product.Membrane.NoRecord}
	}
	if bound {
		mode := binding["mode"]
		if mode != product.Membrane.BoundMode {
			return Verdict{Result: "FAIL", Reason: fmt.Sprintf(product.Membrane.WrongBoundMode, pyRepr(mode))}
		}
		var missing []string
		for _, key := range []string{"binary", "subsystems"} {
			if _, present := binding[key]; !present {
				missing = append(missing, key)
			}
		}
		sort.Strings(missing)
		if len(missing) > 0 {
			return Verdict{Result: "FAIL", Reason: product.Membrane.MissingFields + pyList(missing)}
		}
		return Verdict{
			Result:      "PASS",
			Witness:     product.Membrane.BoundWitness,
			Disposition: "bound", Binary: binding["binary"],
		}
	}
	mode := binding["mode"]
	if mode != "off" && mode != "unusable" {
		return Verdict{Result: "FAIL", Reason: fmt.Sprintf(product.Membrane.UnknownUnboundMode, pyRepr(mode))}
	}
	note, noteIsString := binding["note"].(string)
	if !noteIsString || strings.TrimSpace(note) == "" {
		return Verdict{Result: "FAIL", Reason: fmt.Sprintf(product.Membrane.NoNote, pyRepr(mode))}
	}
	return Verdict{
		Result:      "PASS",
		Witness:     fmt.Sprintf(product.Membrane.UnboundWitness, pyRepr(mode)),
		Disposition: stringOf(mode),
	}
}

func pyRepr(value any) string {
	switch typed := value.(type) {
	case nil:
		return "None"
	case string:
		return "'" + typed + "'"
	default:
		return fmt.Sprint(typed)
	}
}
