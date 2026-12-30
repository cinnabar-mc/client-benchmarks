package main

import (
	"bytes"
	"crypto/sha256"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"os"

	"github.com/df-mc/goleveldb/leveldb"
	"github.com/df-mc/goleveldb/leveldb/opt"
	"github.com/sandertv/gophertunnel/minecraft/nbt"
	"github.com/sandertv/gophertunnel/minecraft/protocol"
)

var le = binary.LittleEndian

type worldReader interface {
	Get([]byte, *opt.ReadOptions) ([]byte, error)
}

// Overworld keys have no dimension suffix.
func key(x, z int, tag byte) []byte {
	return append(le.AppendUint32(le.AppendUint32(nil, uint32(x)), uint32(z)), tag)
}

// Generation checks all columns live. Only the parity sample and stored stream require persistence.
func digest(db worldReader, r request) ([]string, error) {
	var hashes []string
	for z := -r.Width / 2; z <= r.Width/2; z++ {
		for x := -r.Width / 2; x <= r.Width/2; x++ {
			if r.Samples > 0 {
				if len(hashes) == r.Samples {
					return hashes, nil
				}
				if x < -r.SampleWidth/2 || x > r.SampleWidth/2 || z < -r.SampleWidth/2 || z > r.SampleWidth/2 {
					continue
				}
			}
			cx, cz := x+r.CenterX, z+r.CenterZ
			version, err := db.Get(key(cx, cz, 0x2c), nil)
			if err != nil || len(version) != 1 {
				return nil, fmt.Errorf("missing chunk version at %d,%d", cx, cz)
			}
			terrain, err := db.Get(key(cx, cz, 0x2b), nil)
			if err != nil || len(terrain) < 512 {
				return nil, fmt.Errorf("missing height/biome data at %d,%d: %v", cx, cz, err)
			}
			if r.Samples == 0 {
				if _, err := db.Get(append(key(cx, cz, 0x2f), 0xfc), nil); err != nil {
					return nil, fmt.Errorf("missing bottom subchunk at %d,%d: %w", cx, cz, err)
				}
				continue
			}
			hash, err := columnHash(db, cx, cz, terrain)
			if err != nil {
				return nil, fmt.Errorf("column %d,%d: %w", cx, cz, err)
			}
			hashes = append(hashes, hash)
		}
	}
	return hashes, nil
}

// The height map, palette ordering, unused entries and index padding are storage details.
func columnHash(db worldReader, x, z int, terrain []byte) (string, error) {
	h := sha256.New()
	biomes := bytes.NewBuffer(terrain[512:])
	var last [32]byte
	for y := -4; y < 20; y++ {
		header, err := biomes.ReadByte()
		if err != nil {
			return "", fmt.Errorf("biomes at y=%d: %w", y, err)
		}
		if header == 0xff {
			if y == -4 {
				return "", errors.New("initial biome repeat")
			}
		} else {
			indices, count, err := indices(biomes, header, false)
			if err != nil {
				return "", err
			}
			ids := biomes.Next(4 * count)
			if len(ids) != 4*count {
				return "", errors.New("truncated biomes")
			}
			var decoded [4096 * 4]byte
			for i, index := range indices {
				copy(decoded[i*4:i*4+4], ids[4*int(index):])
			}
			last = sha256.Sum256(decoded[:])
		}
		h.Write(last[:])
		data, err := db.Get(append(key(x, z, 0x2f), byte(y)), nil)
		if err != nil && (!errors.Is(err, leveldb.ErrNotFound) || y == -4) {
			return "", err
		}
		if err == nil {
			layers, err := diskLayers(data)
			if err != nil {
				return "", fmt.Errorf("subchunk %d: %w", y, err)
			}
			for n, layer := range layers {
				digest, ok, err := layer.canonical()
				if err != nil {
					return "", err
				}
				if ok {
					h.Write([]byte{byte(n)})
					h.Write(digest[:])
				}
			}
		}
		h.Write([]byte{0xff})
	}
	if biomes.Len() != 0 {
		return "", errors.New("extra biome data")
	}
	return fmt.Sprintf("%x", h.Sum(nil)), nil
}

// Decode exactly 4096 XZY entries. Each word may have unused high bits.
func indices(buf *bytes.Buffer, header byte, network bool) (*[4096]uint16, int, error) {
	bits := int(header >> 1)
	var out [4096]uint16
	switch bits {
	case 0:
		return &out, 1, nil
	case 1, 2, 3, 4, 5, 6, 8, 16:
	default:
		return nil, 0, fmt.Errorf("unsupported storage width %d", bits)
	}
	per := 32 / bits
	n := 4 * ((4096 + per - 1) / per)
	words := buf.Next(n)
	if len(words) != n {
		return nil, 0, errors.New("truncated palette indices")
	}
	var count int32
	if network {
		if err := protocol.Varint32(buf, &count); err != nil {
			return nil, 0, err
		}
	} else if err := binary.Read(buf, le, &count); err != nil {
		return nil, 0, err
	}
	if count < 1 || int(count) > 1<<bits {
		return nil, 0, errors.New("invalid palette length")
	}
	for i := range out {
		w := le.Uint32(words[4*(i/per):])
		index := (w >> ((i % per) * bits)) & ((1 << bits) - 1)
		if index >= uint32(count) {
			return nil, 0, errors.New("invalid palette index")
		}
		out[i] = uint16(index)
	}
	return &out, int(count), nil
}

type blockState struct {
	Name   string
	States map[string]any
}

type storage struct {
	indices *[4096]uint16
	palette []blockState
}

// Assign IDs on first use, folding duplicate states. Missing and all-air layers agree.
func (s storage) canonical() ([32]byte, bool, error) {
	ids := make(map[string]uint16)
	remap := make([]int, len(s.palette))
	var decoded [8192]byte
	h := sha256.New()
	nonAir := false
	for i, index := range s.indices {
		id := remap[index]
		if id == 0 {
			state := s.palette[index]
			if state.Name != "minecraft:air" {
				nonAir = true
			}
			if state.States == nil {
				state.States = map[string]any{}
			}
			// JSON sorts state names. The NBT version and other metadata are excluded.
			key, err := json.Marshal(state)
			if err != nil {
				return [32]byte{}, false, err
			}
			existing, ok := ids[string(key)]
			if !ok {
				existing = uint16(len(ids) + 1)
				ids[string(key)] = existing
				h.Write(le.AppendUint32(nil, uint32(len(key))))
				h.Write(key)
			}
			id = int(existing)
			remap[index] = id
		}
		le.PutUint16(decoded[2*i:], uint16(id))
	}
	h.Write(decoded[:])
	return [32]byte(h.Sum(nil)), nonAir, nil
}

func diskLayers(data []byte) ([]storage, error) {
	if len(data) < 3 || (data[0] != 8 && data[0] != 9) || data[1] > 2 {
		return nil, errors.New("invalid disk subchunk")
	}
	start := 2
	if data[0] == 9 {
		start++
	}
	buf := bytes.NewBuffer(data[start:])
	layers := make([]storage, int(data[1]))
	for n := range layers {
		header, err := buf.ReadByte()
		if err != nil || header&1 != 0 {
			return nil, errors.New("invalid disk palette")
		}
		idx, count, err := indices(buf, header, false)
		if err != nil {
			return nil, err
		}
		palette := make([]blockState, count)
		d := nbt.NewDecoderWithEncoding(buf, nbt.LittleEndian)
		for i := range palette {
			var entry map[string]any
			if err := d.Decode(&entry); err != nil {
				return nil, err
			}
			palette[i].Name, _ = entry["name"].(string)
			if states, present := entry["states"]; present {
				var ok bool
				palette[i].States, ok = states.(map[string]any)
				if !ok {
					return nil, errors.New("invalid block states")
				}
			}
			if palette[i].Name == "" {
				return nil, errors.New("block name missing")
			}
		}
		layers[n] = storage{idx, palette}
	}
	return layers, nil
}

// The blast census needs the solid layer only.
func layer(data []byte) ([]string, error) {
	layers, err := diskLayers(data)
	if err != nil {
		return nil, err
	}
	if len(layers) == 0 {
		return nil, errors.New("missing solid layer")
	}
	solid := layers[0]
	names := make([]string, 4096)
	for i, index := range solid.indices {
		names[i] = solid.palette[index].Name
	}
	return names, nil
}

// Count holes and leftovers only in the original charge and its one-block dirt shell.
func blast(db worldReader, r request) (map[string]int, error) {
	changed := map[[2]int]bool{}
	cache := map[[3]int][]string{}
	lost, left := 0, 0
	for x := r.Min[0]; x <= r.Max[0]; x++ {
		for z := r.Min[2]; z <= r.Max[2]; z++ {
			for y := r.Min[1]; y <= r.Max[1]; y++ {
				if x == 0 && z == 0 && y == r.Max[1] {
					continue
				} // ignition block
				pos := [3]int{x >> 4, y >> 4, z >> 4}
				if cache[pos] == nil {
					data, err := db.Get(append(key(pos[0], pos[2], 0x2f), byte(pos[1])), nil)
					if err != nil {
						return nil, fmt.Errorf("reading blast site %v: %w", pos, err)
					}
					cache[pos], err = layer(data)
					if err != nil {
						return nil, err
					}
				}
				switch name := cache[pos][(x&15)*256+(z&15)*16+(y&15)]; name {
				case "minecraft:tnt":
					left++
				case "minecraft:air":
					lost++
					changed[[2]int{x >> 4, z >> 4}] = true
				case "minecraft:dirt":
				default:
					return nil, fmt.Errorf("unexpected block in blast site: %q", name)
				}
			}
		}
	}
	return map[string]int{"blocks_destroyed": lost, "leftover_tnt": left, "chunks_modified": len(changed)}, nil
}

// Inspection never writes to the stopped server's database.
func inspect(r request) error {
	db, err := openWorld(r.Database)
	if err != nil {
		return err
	}
	var out any
	if r.Width > 0 {
		out, err = digest(db, r)
	} else {
		out, err = blast(db, r)
	}
	if err := errors.Join(err, db.Close()); err != nil {
		return err
	}
	return json.NewEncoder(os.Stdout).Encode(out)
}
