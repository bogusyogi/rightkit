//go:build windows || linux || darwin

package proc

import (
	"io"
	"sync"
	"time"
)

// CapturedOutput is what was kept of a stream.
type CapturedOutput struct {
	Bytes      []byte
	Truncated  bool
	TotalBytes uint64
}

func (c *CapturedOutput) push(chunk []byte, maxBytes int) {
	c.TotalBytes += uint64(len(chunk))
	room := maxBytes - len(c.Bytes)
	if room < 0 {
		room = 0
	}
	keep := len(chunk)
	if room < keep {
		keep = room
	}
	c.Bytes = append(c.Bytes, chunk[:keep]...)
	if keep < len(chunk) {
		c.Truncated = true
	}
}

// OutputCapture reads a stream in the background up to a cap.
type OutputCapture struct {
	mu   sync.Mutex
	data CapturedOutput
	err  error
	done chan struct{}
}

// CaptureOutput starts reading r, keeping at most maxBytes.
func CaptureOutput(r io.Reader, maxBytes int) *OutputCapture {
	c := &OutputCapture{done: make(chan struct{})}
	go func() {
		defer close(c.done)
		if closer, ok := r.(io.Closer); ok {
			defer closer.Close()
		}
		buf := make([]byte, 8*1024)
		for {
			n, err := r.Read(buf)
			if n > 0 {
				c.mu.Lock()
				c.data.push(buf[:n], maxBytes)
				c.mu.Unlock()
			}
			if err != nil {
				if err != io.EOF {
					c.mu.Lock()
					c.err = err
					c.mu.Unlock()
				}
				return
			}
		}
	}()
	return c
}

// Snapshot copies what has been read so far.
func (c *OutputCapture) Snapshot() CapturedOutput {
	c.mu.Lock()
	defer c.mu.Unlock()
	return CapturedOutput{
		Bytes:      append([]byte(nil), c.data.Bytes...),
		Truncated:  c.data.Truncated,
		TotalBytes: c.data.TotalBytes,
	}
}

// TakeError returns the read error once.
func (c *OutputCapture) TakeError() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	err := c.err
	c.err = nil
	return err
}

// Finish waits for the end of the stream.
func (c *OutputCapture) Finish() CapturedOutput {
	<-c.done
	return c.Snapshot()
}

// FinishWithin waits for the end of the stream, at most timeout.
func (c *OutputCapture) FinishWithin(timeout time.Duration) CapturedOutput {
	timer := time.NewTimer(timeout)
	defer timer.Stop()
	select {
	case <-c.done:
	case <-timer.C:
	}
	return c.Snapshot()
}

// IsFinished reports whether the stream has ended.
func (c *OutputCapture) IsFinished() bool {
	select {
	case <-c.done:
		return true
	default:
		return false
	}
}
