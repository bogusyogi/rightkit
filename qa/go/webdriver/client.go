package webdriver

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"strings"
	"time"
)

const elementKey = "element-6066-11e4-a52e-4f735466cecf"

var ErrNoSuchElement = errors.New("no such element")

type Error struct {
	Status  int
	Code    string
	Message string
	Method  string
	Path    string
}

func (e *Error) Error() string {
	return fmt.Sprintf("webdriver %s %s: %s (HTTP %d): %s", e.Method, e.Path, e.Code, e.Status, e.Message)
}

func (e *Error) Is(target error) bool {
	return target == ErrNoSuchElement && e.Code == "no such element"
}

type Client struct {
	base string
	http *http.Client
}

func EndpointFromEnvironment(variable string) (string, bool) {
	value := strings.TrimSpace(os.Getenv(variable))
	return value, value != ""
}

func New(base string) *Client {
	return &Client{
		base: strings.TrimRight(base, "/"),
		http: &http.Client{Timeout: 5 * time.Minute},
	}
}

func (c *Client) Status() (map[string]any, error) {
	var value map[string]any
	err := c.do(http.MethodGet, "/status", nil, &value)
	return value, err
}

func (c *Client) do(method string, path string, body any, out any) error {
	var payload io.Reader
	if body != nil {
		encoded, err := json.Marshal(body)
		if err != nil {
			return fmt.Errorf("encode %s %s: %w", method, path, err)
		}
		payload = bytes.NewReader(encoded)
	} else if method == http.MethodPost {
		payload = strings.NewReader("{}")
	}
	request, err := http.NewRequest(method, c.base+path, payload)
	if err != nil {
		return err
	}
	if payload != nil {
		request.Header.Set("Content-Type", "application/json; charset=utf-8")
	}
	response, err := c.http.Do(request)
	if err != nil {
		return fmt.Errorf("webdriver %s %s: %w", method, path, err)
	}
	defer response.Body.Close()
	data, err := io.ReadAll(response.Body)
	if err != nil {
		return fmt.Errorf("read webdriver %s %s: %w", method, path, err)
	}
	var envelope struct {
		Value json.RawMessage `json:"value"`
	}
	if err := json.Unmarshal(data, &envelope); err != nil {
		return &Error{Status: response.StatusCode, Code: "invalid response", Message: string(data), Method: method, Path: path}
	}
	if response.StatusCode >= 400 {
		var failure struct {
			Error   string `json:"error"`
			Message string `json:"message"`
		}
		_ = json.Unmarshal(envelope.Value, &failure)
		if failure.Error == "" {
			failure.Error = "unknown error"
		}
		return &Error{Status: response.StatusCode, Code: failure.Error, Message: failure.Message, Method: method, Path: path}
	}
	if out == nil || len(envelope.Value) == 0 || string(envelope.Value) == "null" {
		return nil
	}
	if err := json.Unmarshal(envelope.Value, out); err != nil {
		return fmt.Errorf("decode webdriver %s %s value %s: %w", method, path, string(envelope.Value), err)
	}
	return nil
}
