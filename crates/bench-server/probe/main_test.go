package main

import (
	"io"
	"testing"

	"github.com/sandertv/gophertunnel/minecraft"
	"github.com/sandertv/gophertunnel/minecraft/protocol"
	"github.com/sandertv/gophertunnel/minecraft/protocol/packet"
)

type feed struct {
	in, out []packet.Packet
}

func (*feed) GameData() minecraft.GameData { return minecraft.GameData{} }

func (f *feed) ReadPacket() (packet.Packet, error) {
	if len(f.in) == 0 {
		return nil, io.EOF
	}
	p := f.in[0]
	f.in = f.in[1:]
	return p, nil
}

func (f *feed) WritePacket(p packet.Packet) error {
	f.out = append(f.out, p)
	return nil
}

// Headers, duplicate packets and unrelated columns cannot complete a requested column.
func TestRequestedSubchunks(t *testing.T) {
	header := &packet.LevelChunk{Position: protocol.ChunkPos{5, 7}, RawPayload: []byte{1}, SubChunkLimit: protocol.Option(int32(2))}
	first := &packet.SubChunk{Position: protocol.SubChunkPos{5, 0, 7}, SubChunkEntries: []protocol.SubChunkEntry{{
		Offset: protocol.SubChunkOffset{0, -4, 0}, Result: protocol.SubChunkResultSuccess, RawPayload: protocol.Option([]byte{2, 3}),
	}}}
	last := &packet.SubChunk{Position: protocol.SubChunkPos{5, 0, 7}, SubChunkEntries: []protocol.SubChunkEntry{{
		Offset: protocol.SubChunkOffset{0, -3, 0}, Result: protocol.SubChunkResultSuccessAllAir,
	}}}
	packets := []packet.Packet{&packet.LevelChunk{RawPayload: []byte{0}}, header, header, first, first, last, last}
	for i := 1; i <= len(packets); i++ {
		f := &feed{in: packets[:i]}
		done := make(chan delivery, len(packets))
		if err := (target{X: 5, Z: 7}).receive(f, done); err != io.EOF {
			t.Fatal(err)
		}
		if i < 6 {
			if len(done) != 0 {
				t.Fatal("scored an incomplete column")
			}
			continue
		}
		if len(f.out) != 1 || len(f.out[0].(*packet.SubChunkRequest).Offsets) != 2 {
			t.Fatalf("unexpected requests: %v", f.out)
		}
		if len(done) != 1 || <-done != (delivery{Chunks: 1, Bytes: 3}) {
			t.Fatal("expected a single complete payload")
		}
	}
}
