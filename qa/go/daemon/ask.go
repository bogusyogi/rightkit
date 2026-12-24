package daemon

import (
	"encoding/json"
	"errors"
)

// ConnectDefault is Connect on the user's own suite.
func ConnectDefault(service, app string) (*Client, error) {
	suite, err := PerUserDefault()
	if err != nil {
		return nil, err
	}
	return Connect(suite, service, app)
}

// Order connects to service as app, sends one order and hangs up. The error is the connect's or the order's.
func Order(suite Suite, service, app, method string, params any) (json.RawMessage, error) {
	client, err := Connect(suite, service, app)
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
