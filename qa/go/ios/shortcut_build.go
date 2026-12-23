package ios

import (
	"errors"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strconv"
	"strings"
)

// An App Intent String parameter needs text with an embedded attachment: a bare attachment imports as
// an empty field.
func attachment(f *fields, value any, name string) *Object {
	source := f.object(value, name)
	return NewObject().
		Set("Value", NewObject().
			Set("OutputName", f.text(source.Get("output"), name+".output")).
			Set("OutputUUID", f.text(source.Get("of"), name+".of")).
			Set("Type", "ActionOutput")).
		Set("WFSerializationType", "WFTextTokenAttachment")
}

func textParameter(f *fields, value any, name string) *Object {
	return NewObject().
		Set("Value", NewObject().
			Set("string", "\ufffc").
			Set("attachmentsByRange", NewObject().Set("{0, 1}", attachment(f, value, name).Get("Value")))).
		Set("WFSerializationType", "WFTextTokenString")
}

type shortcutSpec struct {
	bundleID, appName, teamID string
}

func actionsFor(f *fields, spec shortcutSpec, value any, name string) []any {
	out := []any{}
	for i, item := range f.list(value, name) {
		at := fmt.Sprintf("%s[%d]", name, i)
		action := f.object(item, at)
		step := func(identifier string, parameters *Object) *Object {
			return NewObject().Set("WFWorkflowActionIdentifier", identifier).Set("WFWorkflowActionParameters", parameters)
		}
		if source, ok := action.Lookup("ifHasValue"); ok {
			group := f.text(action.Get("group"), at+".group")
			conditional := func(parameters *Object) *Object { return step("is.workflow.actions.conditional", parameters) }
			out = append(out, conditional(NewObject().Set("GroupingIdentifier", group).Set("WFCondition", 100.0).Set("WFControlFlowMode", 0.0).
				Set("WFInput", NewObject().Set("Type", "Variable").Set("Variable", attachment(f, source, at+".ifHasValue")))))
			out = append(out, actionsFor(f, spec, action.Get("then"), at+".then")...)
			out = append(out, conditional(NewObject().Set("GroupingIdentifier", group).
				Set("UUID", f.text(action.Get("endId"), at+".endId")).Set("WFControlFlowMode", 2.0)))
			continue
		}
		id := f.text(action.Get("id"), at+".id")
		if source, ok := action.Lookup("copyToClipboard"); ok {
			out = append(out, step("is.workflow.actions.setclipboard",
				NewObject().Set("UUID", id).Set("WFInput", attachment(f, source, at+".copyToClipboard"))))
			continue
		}
		intent := f.text(action.Get("intent"), at+".intent")
		parameters := NewObject().
			Set("AppIntentDescriptor", NewObject().Set("AppIntentIdentifier", intent).Set("BundleIdentifier", spec.bundleID).
				Set("Name", spec.appName).Set("TeamIdentifier", spec.teamID)).
			Set("OpenWhenRun", false).Set("UUID", id)
		if value, ok := action.Lookup("parameters"); ok && value != nil {
			source := f.object(value, at+".parameters")
			for _, key := range source.Keys() {
				parameters.Set(key, textParameter(f, source.Get(key), at+".parameters."+key))
			}
		}
		out = append(out, step(spec.bundleID+"."+intent, parameters))
	}
	return out
}

func shortcutWorkflow(f *fields, source *Object) *Object {
	text := func(name string) string { return f.text(source.Get(name), "shortcut."+name) }
	spec := shortcutSpec{bundleID: text("bundleId"), appName: text("appName"), teamID: text("teamId")}
	minimum := f.number(source.Get("minimumClientVersion"), "shortcut.minimumClientVersion")
	icon := f.object(source.Get("icon"), "shortcut.icon")
	types := []any{}
	for _, value := range f.texts(source.Get("types"), "shortcut.types") {
		types = append(types, value)
	}
	return NewObject().
		Set("WFQuickActionSurfaces", []any{}).
		Set("WFWorkflowActions", actionsFor(f, spec, source.Get("actions"), "shortcut.actions")).
		Set("WFWorkflowAssociatedAppBundleIdentifier", spec.bundleID).
		Set("WFWorkflowClientVersion", text("clientVersion")).
		Set("WFWorkflowHasOutputFallback", false).
		Set("WFWorkflowHasShortcutInputVariables", false).
		Set("WFWorkflowIcon", NewObject().
			Set("WFWorkflowIconGlyphNumber", f.number(icon.Get("glyph"), "shortcut.icon.glyph")).
			Set("WFWorkflowIconStartColor", f.number(icon.Get("startColor"), "shortcut.icon.startColor"))).
		Set("WFWorkflowImportQuestions", []any{}).
		Set("WFWorkflowInputContentItemClasses", []any{}).
		Set("WFWorkflowMinimumClientVersion", minimum).
		Set("WFWorkflowMinimumClientVersionString", jsNumber(minimum)).
		Set("WFWorkflowName", text("name")).
		Set("WFWorkflowOutputContentItemClasses", []any{}).
		Set("WFWorkflowTypes", types)
}

var escapeXML = strings.NewReplacer("&", "&amp;", "<", "&lt;", ">", "&gt;")

func plistNode(out *strings.Builder, value any) {
	switch v := value.(type) {
	case string:
		out.WriteString("<string>" + escapeXML.Replace(v) + "</string>")
	case float64:
		out.WriteString("<integer>" + jsNumber(v) + "</integer>")
	case bool:
		out.WriteString("<" + strconv.FormatBool(v) + "/>")
	case []any:
		out.WriteString("<array>")
		for _, item := range v {
			plistNode(out, item)
		}
		out.WriteString("</array>")
	case *Object:
		out.WriteString("<dict>")
		for _, key := range v.Keys() {
			out.WriteString("<key>" + escapeXML.Replace(key) + "</key>")
			plistNode(out, v.Get(key))
		}
		out.WriteString("</dict>")
	}
}

// shortcutPlist is the unsigned workflow of the shortcut section, and its name.
func shortcutPlist(section any) (name, plist string, err error) {
	f := &fields{}
	source := f.object(section, "shortcut")
	workflow := shortcutWorkflow(f, source)
	if f.err != nil {
		return "", "", f.err
	}
	var out strings.Builder
	out.WriteString("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">")
	plistNode(&out, workflow)
	out.WriteString("</plist>\n")
	name, _ = source.Get("name").(string)
	return name, out.String(), nil
}

// BuildShortcut writes the signed Shortcut of the shortcut section to output (macOS).
func BuildShortcut(section any, output string) error {
	name, plist, err := shortcutPlist(section)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(output), 0o777); err != nil {
		return err
	}
	temp, err := os.MkdirTemp("/tmp", "rightkit-shortcut-")
	if err != nil {
		return err
	}
	defer os.RemoveAll(temp)
	unsigned := filepath.Join(temp, name+".wflow")
	signed := filepath.Join(temp, name+".shortcut")
	if err := os.WriteFile(unsigned, []byte(plist), 0o666); err != nil {
		return err
	}
	for _, args := range [][]string{
		{"/usr/bin/plutil", "-convert", "binary1", unsigned},
		{"/usr/bin/shortcuts", "sign", "--mode", "anyone", "--input", unsigned, "--output", signed},
	} {
		command := exec.Command(args[0], args[1:]...)
		command.Stdin, command.Stdout, command.Stderr = os.Stdin, os.Stdout, os.Stderr
		if err := command.Run(); err != nil {
			var exit *exec.ExitError
			if errors.As(err, &exit) {
				code := "null"
				if exit.ExitCode() >= 0 {
					code = strconv.Itoa(exit.ExitCode())
				}
				return fmt.Errorf("%s exited with %s", args[0], code)
			}
			return fmt.Errorf("spawnSync %s: %w", args[0], err)
		}
	}
	data, err := os.ReadFile(signed)
	if err != nil {
		return err
	}
	return os.WriteFile(output, data, 0o666)
}
