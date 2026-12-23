package stepplugin

import (
	"errors"
	"fmt"
	"os"
	"strings"
	"time"
)

const (
	mcpDefaultS        = 30
	mcpProtocolVersion = "2025-06-18"
)

// McpRequest is what one `mcp` step sends after the handshake: exactly one field is set.
type McpRequest struct {
	// Method is a request the step writes, with `params`.
	Method string
	// Line is sent as it is, so a journey can send what is not a request.
	Line string
}

// MCPRequest is the step's `method` or `line`; exactly one of them.
func MCPRequest(p Params) (McpRequest, error) {
	method, _ := StrOf(p, "method")
	line, _ := StrOf(p, "line")
	switch {
	case method != "" && line != "":
		return McpRequest{}, errors.New("the step takes `method` or `line`, not both")
	case method == "" && line == "":
		return McpRequest{}, errors.New("the step needs the string `method` or `line`")
	}
	return McpRequest{Method: method, Line: line}, nil
}

func mcpSend(link *Link, child string, message any) error {
	text, err := marshal(message)
	if err != nil {
		return err
	}
	_, err = link.Write(child, string(text)+"\n")
	return err
}

// mcpMessage is the next line on the child's stdout that is not blank, as JSON.
func mcpMessage(link *Link, child, what string, deadline time.Time) (any, error) {
	late := fmt.Errorf("the gateway did not answer %s in time", what)
	for {
		left := time.Until(deadline)
		if left <= 0 {
			return nil, late
		}
		read, err := link.Read(child, "line", millis(left))
		if err != nil {
			return nil, err
		}
		if timedOut, _ := field(read, "timed_out").(bool); timedOut {
			return nil, late
		}
		text, _ := field(read, "text").(string)
		if strings.TrimSpace(text) == "" {
			if eof, _ := field(read, "eof").(bool); eof {
				return nil, errors.New("the gateway closed its stdout before answering")
			}
			continue
		}
		message, err := ParseJSON(text)
		if err != nil {
			return nil, errors.New("the gateway wrote a line that is not JSON on stdout")
		}
		return message, nil
	}
}

func mcpResponse(link *Link, child string, id uint64, deadline time.Time) (any, error) {
	what := fmt.Sprintf("request %d", id)
	for {
		message, err := mcpMessage(link, child, what, deadline)
		if err != nil {
			return nil, err
		}
		if !isUint(field(message, "id"), id) {
			continue
		}
		object, _ := message.(map[string]any)
		if failed, ok := object["error"]; ok {
			shown, _ := marshal(failed)
			return nil, fmt.Errorf("the gateway answered request %d with an error: %s", id, shown)
		}
		return object["result"], nil
	}
}

func converse(product *Product, link *Link, child string, request McpRequest, params any, timeout time.Duration) (any, error) {
	deadline := time.Now().Add(timeout)
	initialize := map[string]any{
		"jsonrpc": "2.0",
		"id":      1,
		"method":  "initialize",
		"params": map[string]any{
			"protocolVersion": mcpProtocolVersion,
			"capabilities":    map[string]any{},
			"clientInfo":      map[string]any{"name": product.Plugin, "version": product.Version},
		},
	}
	if err := mcpSend(link, child, initialize); err != nil {
		return nil, err
	}
	initialized, err := mcpResponse(link, child, 1, deadline)
	if err != nil {
		return nil, err
	}
	if request.Method == "initialize" {
		return initialized, nil
	}
	if err := mcpSend(link, child, map[string]any{"jsonrpc": "2.0", "method": "notifications/initialized"}); err != nil {
		return nil, err
	}
	if request.Method == "" {
		if _, err := link.Write(child, request.Line+"\n"); err != nil {
			return nil, err
		}
		return mcpMessage(link, child, "the line", deadline)
	}
	send := map[string]any{"jsonrpc": "2.0", "id": 2, "method": request.Method, "params": params}
	if err := mcpSend(link, child, send); err != nil {
		return nil, err
	}
	return mcpResponse(link, child, 2, deadline)
}

// MCP makes one MCP request to program over stdio, after the handshake. With `method` the answer is that request's
// `result`; with `line` it is the whole next message.
func MCP(product *Product, link *Link, program string, p Params) (any, error) {
	request, err := MCPRequest(p)
	if err != nil {
		return nil, err
	}
	params, ok := p["params"]
	if !ok {
		params = map[string]any{}
	}
	began := time.Now()
	child, err := link.Start(program, nil, true, product.Process+"-mcp")
	if err != nil {
		return nil, err
	}
	result, outcome := converse(product, link, child.ID, request, params, Budget(p, mcpDefaultS))
	if _, why := link.CloseStdin(child.ID); why != nil {
		fmt.Fprintf(os.Stderr, "qa steps: could not close the gateway's input: %v\n", why)
	}
	stopped := false
	if waited, err := link.Wait(child.ID, 5_000); err == nil {
		stopped, _ = field(waited, "exited").(bool)
	}
	if !stopped {
		if _, why := link.Kill(child.ID); why != nil {
			fmt.Fprintf(os.Stderr, "qa steps: could not stop the gateway: %v\n", why)
		}
	}
	if outcome != nil {
		return nil, outcome
	}
	return map[string]any{"result": result, "elapsed_ms": millis(time.Since(began))}, nil
}
