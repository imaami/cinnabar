package proxy

import (
	"context"
	"errors"
	"io"
	"net"

	"github.com/hashimthearab/rust-mcbe/core/internal/streamnet"
	"github.com/sandertv/gophertunnel/minecraft"
)

const unixLocalSocketBufferBytes = 4 << 20

// unixLocalNetwork dials a same-device Bedrock server over a 4-byte length-prefixed Unix stream
// socket so offline devices without an active loopback interface (lo down) can host local worlds.
type unixLocalNetwork struct{}

func (unixLocalNetwork) DialContext(ctx context.Context, address string) (net.Conn, error) {
	var dialer net.Dialer
	raw, err := dialer.DialContext(ctx, "unix", address)
	if err != nil {
		return nil, err
	}
	if unix, ok := raw.(*net.UnixConn); ok {
		_ = unix.SetReadBuffer(unixLocalSocketBufferBytes)
		_ = unix.SetWriteBuffer(unixLocalSocketBufferBytes)
	}
	return &unixPacketConn{FramedConn: streamnet.NewFramedConn(raw)}, nil
}

func (unixLocalNetwork) PingContext(context.Context, string) ([]byte, error) {
	return nil, errors.New("unix local network ping is unsupported")
}

func (unixLocalNetwork) Listen(string) (minecraft.NetworkListener, error) {
	return nil, errors.New("unix local network listen is unsupported")
}

// unixPacketConn adapts streamnet.FramedConn to gophertunnel's optional packet transport
// interfaces. The peer socket is local and owner-only, so packet encryption and the RakNet 0xfe
// batch header are omitted on both ends.
type unixPacketConn struct {
	*streamnet.FramedConn
}

func (*unixPacketConn) BatchHeader() []byte     { return nil }
func (*unixPacketConn) DisableEncryption() bool { return true }

// Read copies one complete framed payload into p when a caller uses io.Reader instead of
// packet.PacketReader.
func (c *unixPacketConn) Read(p []byte) (int, error) {
	payload, err := c.ReadPacket()
	if err != nil {
		return 0, err
	}
	if len(payload) > len(p) {
		return copy(p, payload), io.ErrShortBuffer
	}
	return copy(p, payload), nil
}
