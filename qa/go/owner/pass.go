package owner

import "errors"

// ErrNoPass reports that this machine holds no usable owner pass, so the owner door stays shut.
var ErrNoPass = errors.New("the owner pass is retired, and nothing makes one: drive the app through its `<app>-dev` entry with `right-ctl qa open` (docs/RUNNING-JOURNEYS.md)")
