package ios

import (
	"encoding/json"
	"slices"
)

// Device is one entry of `devicectl list devices --json-output`.
type Device struct {
	Identifier       string `json:"identifier,omitempty"`
	Name             string `json:"name,omitempty"`
	DeviceProperties struct {
		Identifier           string  `json:"identifier,omitempty"`
		Name                 string  `json:"name,omitempty"`
		DDIServicesAvailable *bool   `json:"ddiServicesAvailable,omitempty"`
		DeveloperModeStatus  *string `json:"developerModeStatus,omitempty"`
	} `json:"deviceProperties"`
	HardwareProperties struct {
		UDID          string `json:"udid,omitempty"`
		ProductType   string `json:"productType,omitempty"`
		MarketingName string `json:"marketingName,omitempty"`
		DeviceType    string `json:"deviceType,omitempty"`
	} `json:"hardwareProperties"`
	ConnectionProperties struct {
		// TunnelState is raw: a missing value and null differ.
		TunnelState json.RawMessage `json:"tunnelState,omitempty"`
	} `json:"connectionProperties"`
}

// DeviceReadiness is the judgement of one device.
type DeviceReadiness struct {
	Ready  bool
	ID     string
	Detail string
}

func firstOf(values ...string) string {
	for _, value := range values {
		if value != "" {
			return value
		}
	}
	return ""
}

// ID returns the device's identifier, or "".
func (d Device) ID() string {
	return firstOf(d.Identifier, d.DeviceProperties.Identifier, d.HardwareProperties.UDID)
}

// Readiness reports whether the device can be driven.
func (d Device) Readiness() DeviceReadiness {
	tunnel, null := "unknown", false
	if raw := d.ConnectionProperties.TunnelState; len(raw) > 0 {
		tunnel, null = string(raw), string(raw) == "null"
		var s string
		if !null && json.Unmarshal(raw, &s) == nil {
			tunnel = s
		}
	}
	ddi := d.DeviceProperties.DDIServicesAvailable
	ddiText := "unknown"
	if ddi != nil {
		ddiText = jsString(*ddi, true)
	}
	developerMode := "unknown"
	if status := d.DeviceProperties.DeveloperModeStatus; status != nil {
		developerMode = *status
	}
	id := d.ID()
	name := firstOf(d.DeviceProperties.Name, d.Name, id, "Unnamed device")
	model := firstOf(d.HardwareProperties.ProductType, d.HardwareProperties.MarketingName, "unknown model")
	return DeviceReadiness{
		Ready:  tunnel != "unavailable" && tunnel != "disconnected" && !null && (ddi == nil || *ddi),
		ID:     id,
		Detail: name + " (" + model + ") id=" + id + " tunnel=" + tunnel + " ddi=" + ddiText + " developerMode=" + developerMode,
	}
}

// ParseDevices returns the physical devices in the JSON of `devicectl list devices`; Macs are left out.
func ParseDevices(data []byte) ([]Device, error) {
	var listed struct {
		Result struct {
			Devices []Device `json:"devices"`
		} `json:"result"`
	}
	if err := json.Unmarshal(data, &listed); err != nil {
		return nil, err
	}
	devices := []Device{}
	for _, device := range listed.Result.Devices {
		if firstOf(device.DeviceProperties.Name, device.Name) != "My Mac" && device.HardwareProperties.DeviceType != "Mac" {
			devices = append(devices, device)
		}
	}
	return devices, nil
}

// FindDevice returns the device with this identifier, UDID or name, or nil.
func FindDevice(devices []Device, target string) *Device {
	if target == "" {
		return nil
	}
	for i := range devices {
		d := &devices[i]
		if slices.Contains([]string{d.Identifier, d.DeviceProperties.Identifier, d.HardwareProperties.UDID, d.DeviceProperties.Name, d.Name}, target) {
			return d
		}
	}
	return nil
}

// SelectOneDevice returns the one ready device's id, "multiple", "not-ready", or "" when there is no device.
func SelectOneDevice(devices []Device) string {
	known, ready := 0, []string{}
	for _, device := range devices {
		state := device.Readiness()
		if state.ID == "" {
			continue
		}
		known++
		if state.Ready {
			ready = append(ready, state.ID)
		}
	}
	switch {
	case len(ready) == 1:
		return ready[0]
	case len(ready) > 1:
		return "multiple"
	case known > 0:
		return "not-ready"
	}
	return ""
}
