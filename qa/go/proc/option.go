//go:build windows || linux || darwin

package proc

import (
	"errors"
	"fmt"
	"io/fs"
)

// OptI32 is an optional int32; assertions print it as Some(n) or None.
type OptI32 struct {
	V  int32
	OK bool
}

// Some is a present OptI32.
func Some(v int32) OptI32 { return OptI32{V: v, OK: true} }

// None is an absent OptI32.
func None() OptI32 { return OptI32{} }

// String renders Some(n) or None.
func (o OptI32) String() string {
	if !o.OK {
		return "None"
	}
	return fmt.Sprintf("Some(%d)", o.V)
}

// Get returns the value and whether it is present.
func (o OptI32) Get() (int32, bool) { return o.V, o.OK }

// UnwrapOr returns the value, or d when absent.
func (o OptI32) UnwrapOr(d int32) int32 {
	if o.OK {
		return o.V
	}
	return d
}

// OptU64 is an optional uint64.
type OptU64 struct {
	V  uint64
	OK bool
}

// SomeU64 is a present OptU64.
func SomeU64(v uint64) OptU64 { return OptU64{V: v, OK: true} }

// String renders Some(n) or None.
func (o OptU64) String() string {
	if !o.OK {
		return "None"
	}
	return fmt.Sprintf("Some(%d)", o.V)
}

// Get returns the value and whether it is present.
func (o OptU64) Get() (uint64, bool) { return o.V, o.OK }

// ErrorKindName names the kind of an I/O error.
func ErrorKindName(err error) string {
	switch {
	case err == nil:
		return "None"
	case IsBrokenPipe(err):
		return "BrokenPipe"
	case errors.Is(err, fs.ErrNotExist):
		return "NotFound"
	case errors.Is(err, fs.ErrExist):
		return "AlreadyExists"
	case errors.Is(err, fs.ErrPermission):
		return "PermissionDenied"
	}
	return "Other"
}
