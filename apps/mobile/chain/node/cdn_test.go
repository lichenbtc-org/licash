package node

import (
	"bufio"
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"log/slog"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/btcsuite/btcd/chaincfg/v2"
)

func TestCompactSize(t *testing.T) {
	for _, c := range []struct {
		in    []byte
		value uint64
		ok    bool
	}{
		{nil, 0, false},
		{[]byte{0}, 0, true},
		{[]byte{0xfc}, 0xfc, true},
		{[]byte{0xfd, 0x34, 0x12}, 0x1234, true},
		{[]byte{0xfd, 0x34}, 0, false},
		{[]byte{0xfe, 4, 3, 2, 1}, 0x01020304, true},
		{[]byte{0xff, 8, 7, 6, 5, 4, 3, 2, 1}, 0x0102030405060708, true},
		{[]byte{0xff, 1, 2, 3}, 0, false},
	} {
		value, err := compactSize(bufio.NewReader(bytes.NewReader(c.in)))
		if value != c.value || (err == nil) != c.ok {
			t.Errorf("%x: %d, %v; want %d, %v", c.in, value, err, c.value, c.ok)
		}
	}
}

func TestCDNRefreshRejectsMalformedStatusWithoutReplacingGoodState(t *testing.T) {
	good := cdnStatus{Genesis: chaincfg.RegressionNetParams.GenesisHash.String(), BestFilter: 100, PerFilterFile: 20}
	var mu sync.Mutex
	status := good
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		defer mu.Unlock()
		_ = json.NewEncoder(w).Encode(status)
	}))
	defer server.Close()
	c, err := newCDN(server.URL, &chaincfg.RegressionNetParams, nil, slog.New(slog.DiscardHandler))
	if err != nil {
		t.Fatal(err)
	}
	for _, bad := range []cdnStatus{
		{Genesis: good.Genesis, PerFilterFile: 0},
		{Genesis: good.Genesis, PerFilterFile: maxFiltersPerFile + 1},
		{Genesis: "another chain", PerFilterFile: 20},
		{Genesis: good.Genesis, PerFilterFile: 21},
	} {
		mu.Lock()
		status = bad
		mu.Unlock()
		read := c.read
		if err := c.refresh(); err == nil {
			t.Fatalf("accepted %+v", bad)
		}
		if c.status != good || c.read != read {
			t.Fatal("bad status replaced valid state")
		}
	}
}

func TestFilterCountsAreBoundedBeforeAllocation(t *testing.T) {
	for _, count := range []uint32{maxFiltersPerFile + 1, ^uint32(0)} {
		if err := readFilters(bytes.NewReader(nil), count, nil); err == nil {
			t.Fatalf("accepted count %d", count)
		}
	}
}

func TestPeerOnlyLayoutRefusesLegacyCachesWithoutChangingThem(t *testing.T) {
	base := t.TempDir()
	dir, err := peerDirectory(base)
	if err != nil || dir != filepath.Join(base, "peer-headers-v1") {
		t.Fatalf("fresh: %s, %v", dir, err)
	}
	for _, name := range []string{"block_headers.bin", "reg_filter_headers.bin", "neutrino.db"} {
		path := filepath.Join(base, name)
		if err := os.WriteFile(path, []byte("legacy cache"), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := peerDirectory(base); err == nil {
			t.Fatalf("accepted %s", name)
		}
		if data, err := os.ReadFile(path); err != nil || string(data) != "legacy cache" {
			t.Fatal("modified legacy cache")
		}
		if err := os.Remove(path); err != nil {
			t.Fatal(err)
		}
	}
	if again, err := peerDirectory(base); err != nil || again != dir {
		t.Fatalf("restart: %s, %v", again, err)
	}
}

func TestLegacyCacheIsRefusedBeforeContactingTheCDN(t *testing.T) {
	base := t.TempDir()
	path := filepath.Join(base, "neutrino.db")
	if err := os.WriteFile(path, []byte("unverified cached filters"), 0600); err != nil {
		t.Fatal(err)
	}
	var mu sync.Mutex
	requests := 0
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		mu.Lock()
		requests++
		mu.Unlock()
		w.WriteHeader(http.StatusInternalServerError)
	}))
	defer server.Close()
	_, err := Start(Config{DataDir: base, Params: chaincfg.RegressionNetParams, CDN: server.URL})
	if err == nil || !strings.Contains(err.Error(), "legacy chain data") {
		t.Fatalf("legacy cache: %v", err)
	}
	mu.Lock()
	defer mu.Unlock()
	if requests != 0 {
		t.Fatal("contacted CDN for an unverified store")
	}
	if data, err := os.ReadFile(path); err != nil || string(data) != "unverified cached filters" {
		t.Fatal("changed legacy cache")
	}
}

// collect reads count filters from file as readFilters does.
func collect(file []byte, count uint32) ([][]byte, error) {
	var got [][]byte
	err := readFilters(bytes.NewReader(file), count, func(i uint32, raw []byte) error {
		if i != uint32(len(got)) {
			return fmt.Errorf("filter %d handed as %d", len(got), i)
		}
		got = append(got, raw)
		return nil
	})
	return got, err
}

func TestReadFilters(t *testing.T) {
	long := bytes.Repeat([]byte{7}, 300)
	file := append([]byte{2, 0xaa, 0xbb, 0}, 0xfd, 0x2c, 0x01)
	file = append(file, long...)
	filters, err := collect(file, 3)
	if err != nil {
		t.Fatal(err)
	}
	if len(filters) != 3 || !bytes.Equal(filters[0], []byte{0xaa, 0xbb}) ||
		len(filters[1]) != 0 || !bytes.Equal(filters[2], long) {
		t.Fatalf("%x", filters)
	}
	for name, c := range map[string]struct {
		file  []byte
		count uint32
	}{
		"fewer":     {file, 4},
		"more":      {file, 2},
		"cut short": {file[:len(file)-1], 3},
		"no length": {append(file[:4:4], 0xfd), 2},
		// Said larger than a filter may be: refused before it is read.
		"too large": {[]byte{0xfe, 0, 0, 0x80, 0}, 1},
	} {
		if _, err := collect(c.file, c.count); err == nil {
			t.Errorf("%s: read", name)
		}
	}
	if filters, err := collect(nil, 0); err != nil || len(filters) != 0 {
		t.Errorf("empty: %v %v", filters, err)
	}
	// A filter refused stops the reading: none after it read.
	read := 0
	err = readFilters(bytes.NewReader(file), 3, func(i uint32, _ []byte) error {
		read++
		return errors.New("no match")
	})
	if err == nil || read != 1 {
		t.Fatalf("read on: %d %v", read, err)
	}
}

func TestAFileBeingFetchedHoldsUpOnlyThoseAskingForIt(t *testing.T) {
	c := &cdn{
		status:   cdnStatus{BestFilter: 100, PerFilterFile: 10},
		read:     time.Now(),
		log:      slog.New(slog.DiscardHandler),
		done:     make(map[uint32]bool),
		fetching: make(map[uint32]chan struct{}),
		slots:    make(chan struct{}, cdnFetches),
	}
	tip := func() (uint32, error) { return 100, nil }
	first, per, fetched, wait := c.begin(5, tip)
	if first != 0 || per != 10 || fetched == nil || wait != nil {
		t.Fatalf("not fetched: %d %d %v %v", first, per, fetched, wait)
	}
	// Another file, meanwhile: fetched too, the lock not held.
	_, _, other, wait := c.begin(15, tip)
	if other == nil || wait != nil {
		t.Fatal("another file held up")
	}
	// A third, while two are: left to peers, not marked done.
	if _, _, third, wait := c.begin(25, tip); third != nil || wait != nil {
		t.Fatal("more files fetched at once than allowed")
	}
	c.end(10, other)
	if _, _, third, _ := c.begin(25, tip); third == nil {
		t.Fatal("a file left to peers never fetched")
	} else {
		c.end(20, third)
	}
	// The same file: waited for.
	if _, _, again, wait := c.begin(3, tip); again != nil || wait != fetched {
		t.Fatal("the file being fetched not waited for")
	}
	c.end(first, fetched)
	select {
	case <-fetched:
	default:
		t.Fatal("those waiting not let go")
	}
	// Done: neither fetched again nor waited for.
	if _, _, again, wait := c.begin(3, tip); again != nil || wait != nil {
		t.Fatal("fetched again")
	}
	// Past the filter headers held: not fetched.
	if _, _, past, _ := c.begin(25, func() (uint32, error) { return 25, nil }); past != nil {
		t.Fatal("fetched past the filter headers")
	}
}
