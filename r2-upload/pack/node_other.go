//go:build !darwin

package pack

import "errors"

func nodeOf(string) (node, error) { return node{}, errors.New("a Mac app is packaged on a Mac") }
