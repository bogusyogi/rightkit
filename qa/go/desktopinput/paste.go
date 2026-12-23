package desktopinput

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"os/signal"
	"strings"
	"sync"
	"syscall"
	"time"
)

const (
	targetEnv     = "RIGHTKIT_QA_PASTE_TARGET"
	openTimeout   = 30 * time.Second
	answerTimeout = 5 * time.Second
	textPoll      = 100 * time.Millisecond
	maxLine       = 16 << 20
)

// request is one line from the parent; the first one only names the window.
type request struct {
	Op    string `json:"op,omitempty"`
	Title string `json:"title,omitempty"`
	// Keeper asks for a process without a window.
	Keeper bool `json:"keeper,omitempty"`
	// Keys are the keys the parent holds down, for op "keys".
	Keys []Key `json:"keys,omitempty"`
}

// response is one line to the parent.
type response struct {
	Window  uint64 `json:"window,omitempty"`
	Focused bool   `json:"focused"`
	Text    string `json:"text,omitempty"`
	Error   string `json:"error,omitempty"`
}

var mainCalled bool

// Main serves the paste target window and exits when this process was started as one; otherwise it
// returns at once. TestMain calls it first, on the main goroutine.
func Main() {
	mainCalled = true
	if os.Getenv(targetEnv) == "" {
		return
	}
	// An interrupt aimed at the parent must not end this process before it has released the keys.
	signal.Notify(make(chan os.Signal, 1), os.Interrupt, syscall.SIGTERM)
	shieldTarget()
	if err := serveTarget(os.Stdin, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, "paste target:", err)
		os.Exit(1)
	}
	os.Exit(0)
}

// keysHeld is what the parent holds down, as this process was last told.
var keysHeld struct {
	sync.Mutex
	keys []Key
}

// exitTarget releases the keys a dead parent left down, then ends the process.
func exitTarget(code int) {
	keysHeld.Lock()
	if len(keysHeld.keys) > 0 {
		_, release, err := keyEvents(keysHeld.keys)
		if err == nil {
			err = release()
		}
		if err != nil {
			fmt.Fprintln(os.Stderr, "paste target: release the keys:", err)
			code = 1
		}
	}
	os.Exit(code)
}

// serveTarget runs on the main goroutine. The process ends as soon as the parent's pipe closes.
func serveTarget(in io.Reader, out io.Writer) error {
	lines := bufio.NewScanner(in)
	if !lines.Scan() {
		return errors.New("no window request")
	}
	var first request
	if err := json.Unmarshal(lines.Bytes(), &first); err != nil {
		return err
	}
	var writing sync.Mutex
	encoder := json.NewEncoder(out)
	reply := func(answer response) {
		writing.Lock()
		err := encoder.Encode(answer)
		writing.Unlock()
		if err != nil {
			exitTarget(1)
		}
	}
	requests := make(chan request, 8)
	read := func() {
		for lines.Scan() {
			var next request
			if json.Unmarshal(lines.Bytes(), &next) != nil {
				break
			}
			if next.Op == "keys" {
				keysHeld.Lock()
				keysHeld.keys = next.Keys
				keysHeld.Unlock()
				reply(response{})
				continue
			}
			requests <- next
		}
		exitTarget(0)
	}
	if first.Keeper {
		read()
	}
	go read()
	if err := runPasteWindow(first.Title, requests, reply); err != nil {
		fmt.Fprintln(os.Stderr, "paste target:", err)
	}
	exitTarget(1)
	return nil
}

// PasteTargetOptions names the window. Dir is the working directory of its process; Label names the
// target in errors.
type PasteTargetOptions struct {
	Title string
	Dir   string
	Label string
}

// PasteTarget is an own process with an empty text window in front.
type PasteTarget struct {
	label   string
	cmd     *exec.Cmd
	stdin   io.WriteCloser
	answers chan response
	done    chan struct{}

	mu     sync.Mutex
	broken error
	window uint64

	close    sync.Once
	closeErr error
}

// OpenPasteTarget starts the window and returns only once it has the keyboard focus.
func OpenPasteTarget(ctx context.Context, o PasteTargetOptions) (*PasteTarget, error) {
	if err := targetSupported(); err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(ctx, openTimeout)
	defer cancel()
	p, err := startTarget(o.Dir, o.Label)
	if err != nil {
		return nil, err
	}
	if err := p.open(ctx, o.Title); err != nil {
		return nil, errors.Join(fmt.Errorf("desktopinput: paste target %q: %w", o.Label, err), p.Close())
	}
	return p, nil
}

// startKeeper starts a target process without a window, which only releases keys.
func startKeeper() (*PasteTarget, error) {
	if err := targetSupported(); err != nil {
		return nil, err
	}
	p, err := startTarget("", "key keeper")
	if err != nil {
		return nil, err
	}
	if err := json.NewEncoder(p.stdin).Encode(request{Keeper: true}); err != nil {
		return nil, errors.Join(err, p.Close())
	}
	return p, nil
}

func startTarget(dir, label string) (*PasteTarget, error) {
	if !mainCalled {
		return nil, errors.New("desktopinput: TestMain must call desktopinput.Main() first")
	}
	executable, err := os.Executable()
	if err != nil {
		return nil, fmt.Errorf("desktopinput: own executable: %w", err)
	}

	cmd := exec.Command(executable)
	cmd.Env = append(os.Environ(), targetEnv+"=1")
	cmd.Dir = dir
	cmd.Stderr = os.Stderr
	detach(cmd)
	stdin, err := cmd.StdinPipe()
	if err != nil {
		return nil, err
	}
	stdout, err := cmd.StdoutPipe()
	if err != nil {
		return nil, err
	}
	if err := cmd.Start(); err != nil {
		return nil, fmt.Errorf("desktopinput: start the paste target %q: %w", label, err)
	}
	p := &PasteTarget{label: label, cmd: cmd, stdin: stdin, answers: make(chan response, 1), done: make(chan struct{})}
	go p.read(stdout)
	return p, nil
}

func (p *PasteTarget) read(stdout io.Reader) {
	defer close(p.answers)
	lines := bufio.NewScanner(stdout)
	lines.Buffer(nil, maxLine)
	for lines.Scan() {
		var answer response
		if json.Unmarshal(lines.Bytes(), &answer) != nil {
			return
		}
		select {
		case p.answers <- answer:
		case <-p.done:
			return
		}
	}
}

func (p *PasteTarget) open(ctx context.Context, title string) error {
	if err := json.NewEncoder(p.stdin).Encode(request{Title: title}); err != nil {
		return err
	}
	select {
	case ready, ok := <-p.answers:
		if !ok {
			return errors.New("its process ended before the window was ready")
		}
		if ready.Error != "" {
			return errors.New(ready.Error)
		}
		p.window = ready.Window
	case <-ctx.Done():
		return fmt.Errorf("the window did not open: %w", context.Cause(ctx))
	}
	for {
		err := p.RequireFocus()
		if err == nil {
			return nil
		}
		select {
		case <-ctx.Done():
			return fmt.Errorf("the window did not get the keyboard focus: %w", err)
		case <-time.After(textPoll):
		}
	}
}

// ask sends one request and takes its answer. A missing answer breaks the target for good, so a late
// line is never taken for the answer to the next request.
func (p *PasteTarget) ask(op string, keys ...Key) (response, error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.broken != nil {
		return response{}, p.broken
	}
	fail := func(why string) (response, error) {
		p.broken = fmt.Errorf("desktopinput: paste target %q: %s", p.label, why)
		return response{}, p.broken
	}
	if err := json.NewEncoder(p.stdin).Encode(request{Op: op, Keys: keys}); err != nil {
		return fail("its pipe is closed")
	}
	select {
	case answer, ok := <-p.answers:
		if !ok {
			return fail("its process ended")
		}
		if answer.Error != "" {
			return response{}, fmt.Errorf("desktopinput: paste target %q: %s", p.label, answer.Error)
		}
		return answer, nil
	case <-time.After(answerTimeout):
		return fail("no answer in " + answerTimeout.String())
	}
}

// tellKeys names the keys that are down (none: released) to the process that outlives this one.
func (p *PasteTarget) tellKeys(keys []Key) error {
	_, err := p.ask("keys", keys...)
	return err
}

// Text is what the text box holds, with \n line ends.
func (p *PasteTarget) Text() (string, error) {
	answer, err := p.ask("text")
	return answer.Text, err
}

// Clear empties the text box.
func (p *PasteTarget) Clear() error {
	_, err := p.ask("clear")
	return err
}

// RequireFocus fails, naming the program in front, unless the text box has the keyboard focus.
func (p *PasteTarget) RequireFocus() error {
	answer, err := p.ask("focus")
	if err != nil {
		return errors.Join(ErrFocusLost, err)
	}
	front, ours := frontProgram(p)
	if !answer.Focused || !ours {
		return fmt.Errorf("%w: paste target %q is not focused; in front: %s", ErrFocusLost, p.label, front)
	}
	return nil
}

// focused is the cheap reading a watch and a key hold poll.
func (p *PasteTarget) focused() bool { return quickFocus(p) }

// Watch returns a child of ctx that is cancelled with ErrFocusLost when the focus goes away.
func (p *PasteTarget) Watch(ctx context.Context) (context.Context, context.CancelCauseFunc) {
	return watchFocus(ctx, 2*focusPoll, p.focused)
}

func wordsSeen(text string, minWords int, word string) bool {
	return len(strings.Fields(text)) >= minWords && strings.Contains(strings.ToLower(text), strings.ToLower(word))
}

// WaitText waits until the box holds at least minWords words and, unless word is empty, word in any
// case. It ends with ctx; its error gives lengths, never the text.
func (p *PasteTarget) WaitText(ctx context.Context, minWords int, word string) (string, error) {
	if minWords < 1 && word == "" {
		return "", errors.New("desktopinput: WaitText with no word count and no word cannot fail")
	}
	for {
		text, err := p.Text()
		if err != nil {
			return "", err
		}
		if wordsSeen(text, minWords, word) {
			return strings.TrimSpace(text), nil
		}
		select {
		case <-ctx.Done():
			return "", fmt.Errorf("desktopinput: paste target %q: wanted %d words; saw %d words, %d characters: %w",
				p.label, minWords, len(strings.Fields(text)), len([]rune(text)), context.Cause(ctx))
		case <-time.After(textPoll):
		}
	}
}

// Close ends the window's process.
func (p *PasteTarget) Close() error {
	p.close.Do(func() {
		close(p.done)
		_ = p.stdin.Close()
		exited := make(chan error, 1)
		go func() { exited <- p.cmd.Wait() }()
		select {
		case <-exited:
		case <-time.After(answerTimeout):
			if err := p.cmd.Process.Kill(); err != nil {
				p.closeErr = fmt.Errorf("desktopinput: end the paste target %q: %w", p.label, err)
				return
			}
			<-exited
		}
	})
	return p.closeErr
}
