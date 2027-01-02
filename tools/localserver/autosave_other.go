//go:build !unix

package main

// flushDisks leaves cached file data to the system.
func flushDisks() {}
