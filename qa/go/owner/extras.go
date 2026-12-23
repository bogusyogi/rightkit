package owner

import "errors"

// ProcessAlive reports whether the process is running; a process that exists but cannot be
// inspected counts as alive.
func ProcessAlive(pid uint32) bool { return processAlive(pid) }

// Tail is the last max bytes of s, from a character boundary.
func Tail(s string, max int) string { return tailText(s, max) }

// PNGSize reads the width and height from a PNG header.
func PNGSize(b []byte) (int, int, error) {
	if len(b) < 24 || string(b[:8]) != "\x89PNG\r\n\x1a\n" {
		return 0, 0, errors.New("not a PNG")
	}
	w := int(b[16])<<24 | int(b[17])<<16 | int(b[18])<<8 | int(b[19])
	h := int(b[20])<<24 | int(b[21])<<16 | int(b[22])<<8 | int(b[23])
	return w, h, nil
}

// Rect is the box of the match (an [x,y,w,h] array or an object with x|left, y|top, width|w,
// height|h), or ok false when there is no complete box.
func (m DomMatch) Rect() (x, y, w, h float64, ok bool) {
	switch b := m.Bounds.(type) {
	case []any:
		var n []float64
		for _, e := range b {
			if f, isNum := e.(float64); isNum {
				n = append(n, f)
			}
		}
		if len(n) < 4 {
			return 0, 0, 0, 0, false
		}
		return n[0], n[1], n[2], n[3], true
	case map[string]any:
		find := func(keys ...string) (float64, bool) {
			for _, k := range keys {
				if f, isNum := b[k].(float64); isNum {
					return f, true
				}
			}
			return 0, false
		}
		var okx, oky, okw, okh bool
		x, okx = find("x", "left")
		y, oky = find("y", "top")
		w, okw = find("width", "w")
		h, okh = find("height", "h")
		if !(okx && oky && okw && okh) {
			return 0, 0, 0, 0, false
		}
		return x, y, w, h, true
	}
	return 0, 0, 0, 0, false
}

// AttrOr is Attr with a fallback for an absent attribute.
func (m DomMatch) AttrOr(name, fallback string) string {
	if v, ok := m.Attr(name); ok {
		return v
	}
	return fallback
}

// SetPosition moves the window and returns the settled position after placement.
func (o *OwnerApp) SetPosition(x, y int, window string) (int, int, error) {
	raw, err := o.call("set_position", with(window, Params{"x": x, "y": y}))
	if err != nil {
		return 0, 0, err
	}
	var v map[string]any
	if err := decode(raw, &v); err != nil {
		return 0, 0, err
	}
	settled, _ := v["settled"].(bool)
	timedOut, present := v["placementTimedOut"].(bool)
	if !settled || !present || timedOut {
		return 0, 0, errf("set_position did not settle after placement: %v", v)
	}
	gotX, okX := v["x"].(float64)
	gotY, okY := v["y"].(float64)
	if !okX || !okY {
		return 0, 0, errf("set_position returned no position: %v", v)
	}
	return int(gotX), int(gotY), nil
}

// DropFile drops the file at path on the webview at x, y.
func (o *OwnerApp) DropFile(path string, x, y float64, window string) error {
	_, err := o.call("drop_file", with(window, Params{"path": path, "x": Float(x), "y": Float(y)}))
	return err
}
