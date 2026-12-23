package owner

import "errors"

// ErrNoPass reports that this machine holds no usable owner pass, so the owner door stays shut.
var ErrNoPass = errors.New("no owner pass on this machine")
