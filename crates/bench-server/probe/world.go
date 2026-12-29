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
)

var le = binary.LittleEndian

// Overworld keys have no dimension suffix.
func key(x, z int, tag byte) []byte {
	return append(le.AppendUint32(le.AppendUint32(nil, uint32(x)), uint32(z)), tag)
}

// Generation checks all columns live. Only the parity sample and stored stream require persistence.
func digest(db *leveldb.DB, r request) ([]string, error) {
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
			terrain, err := db.Get(key(cx, cz, 0x2b), nil)
			if err != nil || len(terrain) < 512 {
				return nil, fmt.Errorf("missing height/biome data at %d,%d: %v", cx, cz, err)
			}
			if ok, err := db.Has(append(key(cx, cz, 0x2f), 0xfc), nil); err != nil || !ok {
				return nil, fmt.Errorf("missing bottom subchunk at %d,%d", cx, cz)
			}
			if r.Samples == 0 {
				continue
			}
			h := sha256.New()
			h.Write(le.AppendUint32(nil, uint32(len(terrain))))
			h.Write(terrain)
			for y := -4; y < 20; y++ {
				data, err := db.Get(append(key(cx, cz, 0x2f), byte(y)), nil)
				if err != nil && (!errors.Is(err, leveldb.ErrNotFound) || y == -4) {
					return nil, fmt.Errorf("subchunk %d,%d,%d: %w", x, y, z, err)
				}
				h.Write(le.AppendUint32(nil, uint32(len(data))))
				h.Write(data)
			}
			hashes = append(hashes, fmt.Sprintf("%x", h.Sum(nil)))
		}
	}
	return hashes, nil
}

// Decode the solid layer of a saved Bedrock subchunk in XZY order.
func layer(data []byte) ([]string, error) {
	if len(data) < 4 || data[0] != 9 || data[1] == 0 || data[3]&1 != 0 {
		return nil, errors.New("invalid v9 disk subchunk")
	}
	bits := int(data[3] >> 1)
	if bits > 16 {
		return nil, errors.New("invalid palette width")
	}
	buf := bytes.NewBuffer(data[4:])
	count := uint32(1)
	var words []uint32
	per := 4096
	if bits > 0 {
		per = 32 / bits
		words = make([]uint32, (4096+per-1)/per)
		if err := binary.Read(buf, le, words); err != nil {
			return nil, err
		}
		if err := binary.Read(buf, le, &count); err != nil {
			return nil, err
		}
	}
	if count == 0 || count > 1<<bits {
		return nil, errors.New("invalid palette size")
	}
	names := make([]string, count)
	d := nbt.NewDecoderWithEncoding(buf, nbt.LittleEndian)
	for i := range names {
		var block map[string]any
		if err := d.Decode(&block); err != nil {
			return nil, err
		}
		names[i], _ = block["name"].(string)
	}
	out := make([]string, 4096)
	for i := range out {
		index := uint32(0)
		if bits > 0 {
			index = (words[i/per] >> ((i % per) * bits)) & ((1 << bits) - 1)
		}
		if index >= count {
			return nil, errors.New("invalid palette index")
		}
		out[i] = names[index]
	}
	return out, nil
}

// Count holes and leftovers only in the original charge and its one-block dirt shell.
func blast(db *leveldb.DB, r request) (map[string]int, error) {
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
	db, err := leveldb.OpenFile(r.Database, &opt.Options{ReadOnly: true, ErrorIfMissing: true})
	if err != nil {
		return err
	}
	defer db.Close()
	var out any
	if r.Width > 0 {
		out, err = digest(db, r)
	} else {
		out, err = blast(db, r)
	}
	if err != nil {
		return err
	}
	return json.NewEncoder(os.Stdout).Encode(out)
}
