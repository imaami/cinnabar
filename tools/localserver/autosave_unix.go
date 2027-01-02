//go:build unix

package main

import "syscall"

// flushDisks writes cached file data out, which for USB sticks can otherwise take half a minute.
func flushDisks() { syscall.Sync() }
