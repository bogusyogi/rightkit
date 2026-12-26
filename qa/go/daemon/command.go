package daemon

import (
	"encoding/json"
	"fmt"
	"time"
)

// Command says hello as app to the user's own host of service, runs the product command name with args and returns its
// result object. The command may take up to within.
func Command(service, app, name string, args map[string]any, within time.Duration) (map[string]any, error) {
	suite, err := PerUserDefault()
	if err != nil {
		return nil, err
	}
	client, err := Connect(suite, service, app)
	if err != nil {
		return nil, err
	}
	defer client.Close()
	client.SetDeadline(within)
	reply, err := client.Call("command", map[string]any{"name": name, "args": args})
	if err != nil {
		return nil, err
	}
	var out map[string]any
	if err := json.Unmarshal(reply, &out); err != nil {
		return nil, fmt.Errorf("%s: %w", name, err)
	}
	inner, wrapped := out["result"]
	if !wrapped {
		return out, nil
	}
	if result, ok := inner.(map[string]any); ok {
		return result, nil
	}
	return nil, fmt.Errorf("%s answers no object", name)
}
