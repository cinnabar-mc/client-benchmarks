package main

import (
	"errors"
	"fmt"
	"io"

	"github.com/df-mc/goleveldb/leveldb"
	"github.com/df-mc/goleveldb/leveldb/journal"
	"github.com/df-mc/goleveldb/leveldb/opt"
	ldbstore "github.com/df-mc/goleveldb/leveldb/storage"
)

// BDS can compact while a journal is live, advancing the manifest sequence past its first batch.
type worldStore struct {
	ldbstore.Storage
	writes map[string][]byte
}

func (s *worldStore) Put(k, v []byte) {
	// A zero-length value must remain distinct from a tombstone.
	s.writes[string(k)] = append([]byte{}, v...)
}

func (s *worldStore) Delete(k []byte) { s.writes[string(k)] = nil }

// Let LevelDB select live journals in manifest order. Hand back each at EOF after replay.
func (s *worldStore) Open(fd ldbstore.FileDesc) (ldbstore.Reader, error) {
	r, err := s.Storage.Open(fd)
	if err != nil || fd.Type != ldbstore.TypeJournal {
		return r, err
	}
	if err := s.replay(r); err != nil {
		r.Close()
		return nil, fmt.Errorf("%s: %w", fd, err)
	}
	return r, nil
}

type droppedRecord struct{ err error }

// The strict reader still skips orphan fragments, reporting them only to the dropper.
func (d *droppedRecord) Drop(err error) { d.err = err }

func (s *worldStore) replay(r io.Reader) error {
	var dropped droppedRecord
	log := journal.NewReader(r, &dropped, true, true)
	for {
		record, err := log.Next()
		if dropped.err != nil {
			return dropped.err
		}
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return err
		}
		data, err := io.ReadAll(record)
		if err != nil {
			return err
		}
		// The header holds an eight-byte sequence and a four-byte operation count.
		if len(data) < 12 {
			return errors.New("truncated journal batch")
		}
		var batch leveldb.Batch
		if err := batch.Load(data[12:]); err != nil {
			return err
		}
		if uint64(batch.Len()) != uint64(le.Uint32(data[8:])) {
			return errors.New("incorrect journal batch length")
		}
		if err := batch.Replay(s); err != nil {
			return err
		}
	}
}

type worldDB struct {
	store  *worldStore
	tables *leveldb.DB
}

func openWorld(path string) (*worldDB, error) {
	files, err := ldbstore.OpenFile(path, true)
	if err != nil {
		return nil, err
	}
	store := &worldStore{Storage: files, writes: make(map[string][]byte)}
	db, err := leveldb.Open(store, &opt.Options{ReadOnly: true, ErrorIfMissing: true, Strict: opt.StrictAll})
	if err != nil {
		files.Close()
		return nil, err
	}
	return &worldDB{store, db}, nil
}

func (w *worldDB) Close() error {
	return errors.Join(w.tables.Close(), w.store.Close())
}

func (w *worldDB) Get(key []byte, opts *opt.ReadOptions) ([]byte, error) {
	if v, ok := w.store.writes[string(key)]; ok {
		if v == nil {
			return nil, leveldb.ErrNotFound
		}
		return v, nil
	}
	return w.tables.Get(key, opts)
}
