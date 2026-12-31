package main

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"math"
	"net"
	"os"
	"sync"

	"github.com/df-mc/dragonfly/server"
	"github.com/sandertv/gophertunnel/minecraft"
)

const (
	unixTargetPrefix      = "unix:"
	unixSocketBufferBytes = 4 << 20
	unixMaxFrameLen       = 64 << 20 // matches core/internal/bridgecontract.MaxFrameLen
	unixListenerID        = 1
)

// unixServerListener returns a Dragonfly listener factory accepting local framed Unix domain
// socket connections at path without opening any IPv4/IPv6, TCP, UDP, or loopback sockets.
func unixServerListener(path string) func(server.Config) (server.Listener, error) {
	return func(conf server.Config) (server.Listener, error) {
		return server.ListenNetwork(conf, unixLocalNetwork{}, path)
	}
}

// unixLocalNetwork implements minecraft.Network over a 4-byte big-endian length-prefixed Unix
// stream socket, matching core/proxy's unixLocalNetwork wire framing.
type unixLocalNetwork struct{}

func (unixLocalNetwork) DialContext(ctx context.Context, address string) (net.Conn, error) {
	if address == "" {
		return nil, errors.New("unix local network: empty socket path")
	}
	var dialer net.Dialer
	raw, err := dialer.DialContext(ctx, "unix", address)
	if err != nil {
		return nil, err
	}
	tuneUnixConn(raw)
	return &unixFramedConn{Conn: raw}, nil
}

func (unixLocalNetwork) PingContext(context.Context, string) ([]byte, error) {
	return nil, errors.New("unix local network ping is unsupported")
}

func (unixLocalNetwork) Listen(address string) (minecraft.NetworkListener, error) {
	if address == "" {
		return nil, errors.New("unix local network: empty socket path")
	}
	if err := removeStaleUnixSocket(address); err != nil {
		return nil, err
	}
	ln, err := net.Listen("unix", address)
	if err != nil {
		return nil, err
	}
	if err := os.Chmod(address, 0o600); err != nil {
		_ = ln.Close()
		return nil, fmt.Errorf("secure unix socket %q: %w", address, err)
	}
	return &unixLocalListener{Listener: ln}, nil
}

func removeStaleUnixSocket(path string) error {
	info, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	if info.Mode()&os.ModeSocket == 0 {
		return fmt.Errorf("unix local network: %q already exists and is not a socket", path)
	}
	return os.Remove(path)
}

func tuneUnixConn(conn net.Conn) {
	if unix, ok := conn.(*net.UnixConn); ok {
		_ = unix.SetReadBuffer(unixSocketBufferBytes)
		_ = unix.SetWriteBuffer(unixSocketBufferBytes)
	}
}

type unixLocalListener struct {
	net.Listener
}

func (l *unixLocalListener) Accept() (net.Conn, error) {
	raw, err := l.Listener.Accept()
	if err != nil {
		return nil, err
	}
	tuneUnixConn(raw)
	return &unixFramedConn{Conn: raw}, nil
}

func (*unixLocalListener) ID() int64 { return unixListenerID }

func (*unixLocalListener) PongData(data []byte) {
	if len(data) > math.MaxInt16 {
		panic("unix local listener: pong data exceeds math.MaxInt16")
	}
}

// unixFramedConn wraps a Unix stream connection with 4-byte big-endian length-prefixed framing
// and implements gophertunnel's PacketReader, BatchHeaderer, and EncryptionDisabler interfaces.
type unixFramedConn struct {
	net.Conn
	writeMu     sync.Mutex
	writeHeader [4]byte
	parts       [2][]byte
	buffers     net.Buffers
}

func (*unixFramedConn) BatchHeader() []byte     { return nil }
func (*unixFramedConn) DisableEncryption() bool { return true }

// ReadPacket reads one complete framed Bedrock batch payload.
func (c *unixFramedConn) ReadPacket() ([]byte, error) {
	var header [4]byte
	if _, err := io.ReadFull(c.Conn, header[:]); err != nil {
		return nil, err
	}
	length := binary.BigEndian.Uint32(header[:])
	if length == 0 || uint64(length) > unixMaxFrameLen {
		return nil, fmt.Errorf("unix local network: invalid frame length %d", length)
	}
	payload := make([]byte, int(length))
	if _, err := io.ReadFull(c.Conn, payload); err != nil {
		if errors.Is(err, io.EOF) {
			return nil, io.ErrUnexpectedEOF
		}
		return nil, err
	}
	return payload, nil
}

// Read copies one complete framed payload into p when called through io.Reader.
func (c *unixFramedConn) Read(p []byte) (int, error) {
	payload, err := c.ReadPacket()
	if err != nil {
		return 0, err
	}
	if len(payload) > len(p) {
		return copy(p, payload), io.ErrShortBuffer
	}
	return copy(p, payload), nil
}

// Write writes b as one atomic length-prefixed frame.
func (c *unixFramedConn) Write(b []byte) (int, error) {
	if len(b) == 0 || uint64(len(b)) > unixMaxFrameLen {
		return 0, fmt.Errorf("unix local network: invalid frame length %d", len(b))
	}
	c.writeMu.Lock()
	defer c.writeMu.Unlock()

	header := c.writeHeader[:]
	binary.BigEndian.PutUint32(header, uint32(len(b)))
	c.parts = [2][]byte{header, b}
	c.buffers = c.parts[:]
	written, err := c.buffers.WriteTo(c.Conn)
	clear(c.parts[:])
	c.buffers = nil
	if err == nil && written < int64(len(header)+len(b)) {
		written, err = writeRemainingUnixFrame(c.Conn, header, b, written)
	}
	if written < int64(len(header)) {
		return 0, err
	}
	return int(written) - len(header), err
}

func writeRemainingUnixFrame(w io.Writer, header, payload []byte, written int64) (int64, error) {
	skip := written
	for _, part := range [2][]byte{header, payload} {
		if skip >= int64(len(part)) {
			skip -= int64(len(part))
			continue
		}
		remaining := part[skip:]
		for len(remaining) > 0 {
			n, err := w.Write(remaining)
			written += int64(n)
			if err != nil {
				return written, err
			}
			if n == 0 {
				return written, io.ErrNoProgress
			}
			remaining = remaining[n:]
		}
		skip = 0
	}
	return written, nil
}
