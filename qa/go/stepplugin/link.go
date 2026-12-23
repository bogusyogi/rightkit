package stepplugin

import (
	"bufio"
	"bytes"
	"errors"
	"fmt"
	"io"
	"os"
	"unicode/utf8"
)

// FrameLimit is the longest line either side may send.
const FrameLimit = 8 * 1024 * 1024

type invalidData struct{ why string }

func (e invalidData) Error() string { return e.why }

// Invalid is the error of a message that breaks the protocol.
func Invalid(why string) error { return invalidData{why} }

// Child is a program the runner started for the plugin.
type Child struct {
	ID string
	// StderrLog is the file that receives the program's stderr.
	StderrLog string
}

// Link is the plugin's end of the pipe to the runner. It is not safe for concurrent use.
type Link struct {
	reader *bufio.Reader
	writer io.Writer
	next   uint64
}

// NewLink speaks over r and w.
func NewLink(r io.Reader, w io.Writer) *Link {
	return &Link{reader: bufio.NewReader(r), writer: w}
}

// StdioLink speaks over this process's stdin and stdout. The plugin must not print to stdout itself.
func StdioLink() *Link { return NewLink(os.Stdin, os.Stdout) }

// ReadFrame returns the next object, or nil with no error at the end of the input. Blank lines are skipped.
func (l *Link) ReadFrame() (map[string]any, error) {
	for {
		line, err := l.reader.ReadBytes('\n')
		if err != nil && !errors.Is(err, io.EOF) {
			return nil, err
		}
		if len(line) == 0 {
			return nil, nil
		}
		if !utf8.Valid(line) {
			return nil, Invalid("the runner sent a line that is not UTF-8")
		}
		text := bytes.TrimSpace(line)
		if len(text) == 0 {
			continue
		}
		if len(text) > FrameLimit {
			return nil, Invalid("the runner sent a frame over the limit")
		}
		value, err := ParseJSON(string(text))
		if err != nil {
			return nil, Invalid(err.Error())
		}
		object, ok := value.(map[string]any)
		if !ok {
			return nil, Invalid("the runner sent a message that is not an object")
		}
		return object, nil
	}
}

// WriteFrame sends one value as one line.
func (l *Link) WriteFrame(value any) error {
	text, err := marshal(value)
	if err != nil {
		return Invalid(err.Error())
	}
	if len(text) > FrameLimit {
		return Invalid("the message is over the frame limit")
	}
	_, err = l.writer.Write(append(text, '\n'))
	return err
}

// SpawnOp asks the runner to do one thing with a process and returns its answer's `value`.
func (l *Link) SpawnOp(op string, fields map[string]any) (any, error) {
	l.next++
	id := l.next
	message := map[string]any{}
	for k, v := range fields {
		message[k] = v
	}
	message["type"] = "spawn"
	message["id"] = id
	message["op"] = op
	if err := l.WriteFrame(message); err != nil {
		return nil, fmt.Errorf("write the spawn request: %v", err)
	}
	answer, err := l.ReadFrame()
	if err != nil {
		return nil, fmt.Errorf("read the spawn result: %v", err)
	}
	if answer == nil {
		return nil, errors.New("the runner closed the pipe before answering `spawn`")
	}
	if t, _ := answer["type"].(string); t != "spawn_result" || !isUint(answer["id"], id) {
		return nil, fmt.Errorf("expected the spawn_result for %d", id)
	}
	if message, ok := answer["error"].(string); ok {
		return nil, errors.New(message)
	}
	return answer["value"], nil
}

// Start has the runner start program with args; stdin keeps its input open for Write.
func (l *Link) Start(program string, args []string, stdin bool, label string) (Child, error) {
	// Never nil: the runner needs an array.
	args = append([]string{}, args...)
	started, err := l.SpawnOp("start", map[string]any{"program": program, "args": args, "stdin": stdin, "label": label})
	if err != nil {
		return Child{}, err
	}
	id, ok := field(started, "child").(string)
	if !ok {
		return Child{}, errors.New("the runner's start result has no `child`")
	}
	stderrLog, _ := field(started, "stderr_log").(string)
	return Child{ID: id, StderrLog: stderrLog}, nil
}

// Write sends data to the child's stdin.
func (l *Link) Write(child, data string) (any, error) {
	return l.SpawnOp("write", map[string]any{"child": child, "data": data})
}

// CloseStdin closes the child's stdin.
func (l *Link) CloseStdin(child string) (any, error) {
	return l.SpawnOp("close_stdin", map[string]any{"child": child})
}

// Read reads the child's stdout until `line`, `eof` or `any`.
func (l *Link) Read(child, until string, timeoutMs uint64) (any, error) {
	return l.SpawnOp("read", map[string]any{"child": child, "until": until, "timeout_ms": timeoutMs})
}

// Wait waits for the child to exit.
func (l *Link) Wait(child string, timeoutMs uint64) (any, error) {
	return l.SpawnOp("wait", map[string]any{"child": child, "timeout_ms": timeoutMs})
}

// Kill stops the child.
func (l *Link) Kill(child string) (any, error) {
	return l.SpawnOp("kill", map[string]any{"child": child})
}
