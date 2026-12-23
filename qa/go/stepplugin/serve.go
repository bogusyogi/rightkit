// Package stepplugin is the plugin side of the step protocol that rightkit-qa's runner drives: the serve loop, the
// spawn requests, the reads of an installed app and the objects a journey makes and removes. The app names itself in
// a Product and adds its own kinds through Plugin.
//
// The wire is one JSON object per line over stdio, at most FrameLimit bytes. stdout is the protocol channel and
// nothing else; a plugin logs to stderr. A float in a result must be a Float, so that 2.0 does not arrive as 2.
package stepplugin

import "fmt"

const protocol = 1

// Product is the app under test.
type Product struct {
	// Name is the install folder, bundle, data folder, login item and log folder name.
	Name   string
	Vendor string
	// DataRoot is the `root` a step names for the data folder.
	DataRoot string
	Plugin   string
	Version  string
	// Process starts the names of the app's own processes on Windows; own windows are owned by a name starting with Name.
	Process string
	// QA marks everything a journey makes, so cleanup never touches anything else.
	QA           string
	BundlePrefix string
	HelperLabel  string
	// WindowClass is the window class of the always-on-screen surface `screen_read` reports.
	WindowClass string
	// EventLog is the event log in the data folder.
	EventLog string
}

// Plugin is the app's own step kinds on top of the shared ones.
type Plugin interface {
	Kinds() []string
	Step(link *Link, kind string, p Params) (any, error)
	Teardown(link *Link) (any, error)
}

func reply(link *Link, id any, value any, err error) error {
	if err != nil {
		return link.WriteFrame(map[string]any{"type": "error", "id": id, "message": err.Error()})
	}
	return link.WriteFrame(map[string]any{
		"type":     "result",
		"id":       id,
		"value":    value,
		"set_vars": map[string]any{},
		"hold":     map[string]any{},
	})
}

// Serve answers the runner until `shutdown` or the end of its input. A step's error is its answer; an error from
// Serve itself means the protocol is broken.
func Serve(link *Link, product *Product, plugin Plugin) error {
	hello, err := link.ReadFrame()
	if err != nil || hello == nil {
		return err
	}
	if kind, _ := hello["type"].(string); kind != "hello" || !isUint(hello["protocol"], protocol) {
		return Invalid("expected a protocol 1 hello first")
	}
	// Never nil: the runner needs an array.
	kinds := append([]string{}, plugin.Kinds()...)
	if err := link.WriteFrame(map[string]any{
		"type":     "hello",
		"protocol": protocol,
		"name":     product.Plugin,
		"version":  product.Version,
		"kinds":    kinds,
	}); err != nil {
		return err
	}
	for {
		message, err := link.ReadFrame()
		if err != nil || message == nil {
			return err
		}
		id := message["id"]
		switch request, _ := message["type"].(string); request {
		case "shutdown":
			return reply(link, id, nil, nil)
		case "setup":
			err = reply(link, id, nil, nil)
		case "teardown":
			value, failed := plugin.Teardown(link)
			err = reply(link, id, value, failed)
		case "step":
			stepKind, _ := message["kind"].(string)
			params, ok := message["params"].(map[string]any)
			if !ok {
				params = Params{}
			}
			value, failed := plugin.Step(link, stepKind, params)
			err = reply(link, id, value, failed)
		default:
			err = reply(link, id, nil, fmt.Errorf("unknown request type `%s`", request))
		}
		if err != nil {
			return err
		}
	}
}
