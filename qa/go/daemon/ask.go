package daemon

import (
	"encoding/json"
	"errors"
	"os"
)

// ConnectDefault is Connect on the user's own suite, where the real app listens. It skips the test as BLOCKED unless the
// environment variable optIn is 1; t is a *testing.T or a testing.TB.
func ConnectDefault(t interface {
	Helper()
	Skip(...any)
}, optIn, service, app string) (*Client, error) {
	t.Helper()
	if os.Getenv(optIn) != "1" {
		t.Skip("BLOCKED: this connects to the service on the user's own suite; set " + optIn + "=1")
	}
	suite, err := PerUserDefault()
	if err != nil {
		return nil, err
	}
	return Connect(suite, service, app)
}

// Order connects to service as app, sends one order and hangs up. The error is the connect's or the order's.
func Order(suite Suite, service, app, method string, params any) (json.RawMessage, error) {
	return orderWith(ConnectOptions{Suite: suite, Service: service, App: app, Deadline: DefaultDeadline}, method, params)
}

func orderWith(options ConnectOptions, method string, params any) (json.RawMessage, error) {
	client, err := ConnectWith(options)
	if err != nil {
		return nil, err
	}
	defer client.Close()
	return client.Call(method, params)
}

// RefusedWith says whether err is a service's refusal with code.
func RefusedWith(err error, code string) bool {
	var service *ServiceError
	return errors.As(err, &service) && service.Code == code
}
