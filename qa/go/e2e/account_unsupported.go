//go:build !windows && !unix

package e2e

import "os"

func claimSessionLease(string) (*os.File, error) { return nil, os.ErrInvalid }
