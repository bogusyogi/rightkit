package clipboard

import (
	"context"
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"
)

// callTimeout bounds one call; Windows PowerShell can take seconds to start.
const callTimeout = 30 * time.Second

const createNoWindow = 0x08000000

// The text crosses the pipes as UTF-8 bytes: the console code page would change it.
const prelude = `$ErrorActionPreference='Stop'; Add-Type -AssemblyName System.Windows.Forms; $c=[System.Windows.Forms.Clipboard]; $u=New-Object System.Text.UTF8Encoding($false); ` +
	`function Out-Bytes($s){ $b=$u.GetBytes($s); $o=[Console]::OpenStandardOutput(); $o.Write($b,0,$b.Length); $o.Flush() }; `

const readScript = prelude + `Out-Bytes $c::GetText()`

const writeScript = prelude + `$m=New-Object System.IO.MemoryStream; [Console]::OpenStandardInput().CopyTo($m); $t=$u.GetString($m.ToArray()); ` +
	`if($t.Length -eq 0){ $c::Clear() } else { $c::SetText($t) }`

const kindsScript = prelude + `$k=@(); if($c::ContainsFileDropList()){$k+='file'}; if($c::ContainsImage()){$k+='picture'}; if($c::ContainsText()){$k+='text'}; ` +
	`$d=$c::GetDataObject(); if($d -ne $null -and $d.GetFormats($false).Length -gt 0){$k+='other'}; Out-Bytes ($k -join ' ')`

func powershell(input, script string) ([]byte, error) {
	ctx, cancel := context.WithTimeout(context.Background(), callTimeout)
	defer cancel()
	exe := filepath.Join(os.Getenv("SystemRoot"), "System32", "WindowsPowerShell", "v1.0", "powershell.exe")
	cmd := exec.CommandContext(ctx, exe, "-NoLogo", "-NoProfile", "-NonInteractive", "-STA", "-Command", script)
	cmd.SysProcAttr = &syscall.SysProcAttr{HideWindow: true, CreationFlags: createNoWindow}
	cmd.Stdin = strings.NewReader(input)
	out, err := cmd.Output()
	if ctx.Err() != nil {
		return nil, fmt.Errorf("the clipboard: no answer in %s", callTimeout)
	}
	if err != nil {
		return nil, fmt.Errorf("the clipboard: %w", err)
	}
	return out, nil
}

// Read returns the text on the clipboard; it is empty when the clipboard holds no text.
func Read() (string, error) {
	out, err := powershell("", readScript)
	return string(out), err
}

// Write puts value on the clipboard.
func Write(value string) error {
	_, err := powershell(value, writeScript)
	return err
}

func kinds() ([]kind, error) {
	out, err := powershell("", kindsScript)
	if err != nil {
		return nil, err
	}
	var held []kind
	for _, name := range strings.Fields(string(out)) {
		switch name {
		case "file":
			held = append(held, kindFile)
		case "picture":
			held = append(held, kindPicture)
		case "text":
			held = append(held, kindText)
		default:
			held = append(held, kindStyle)
		}
	}
	return held, nil
}
