package node

// A block-dn server supplies compact filter bodies here, and the header
// files of a release's pin (pinned.go), checked against it. Every CDN
// filter must match the filter headers held, from peers or the pin, before
// any of its file is cached. CDN metadata is never a chain authority.

import (
	"bufio"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log/slog"
	"net/http"
	"strings"
	"sync"
	"time"

	"github.com/btcsuite/btcd/btcutil/v2/gcs"
	"github.com/btcsuite/btcd/btcutil/v2/gcs/builder"
	"github.com/btcsuite/btcd/chaincfg/v2"
	"github.com/btcsuite/btcd/chainhash/v2"
	"github.com/lightninglabs/neutrino"
	"github.com/lightninglabs/neutrino/filterdb"
)

const (
	statusTimeout = 10 * time.Second
	fileTimeout   = 5 * time.Minute
	// statusEvery is how often the server's status is read again, for the
	// files it sealed meanwhile.
	statusEvery = time.Minute
	// maxFilterFile bounds a file of filters read.
	maxFilterFile = 128 << 20
	// maxFilter bounds one filter read before it is checked: a block's,
	// of at most 4 MB of weight, holds far less.
	maxFilter = 4 << 20
	// cdnFetches is how many files are fetched at once: past them, peers
	// serve the filters asked, the file fetched later if asked again.
	cdnFetches = 2
	// Bound metadata allocations independently of the HTTP byte budget.
	maxFiltersPerFile = 65_536
)

// cdnStatus is what a block-dn server's /status says of itself.
type cdnStatus struct {
	Genesis       string `json:"chain_genesis_hash"`
	BestFilter    uint32 `json:"best_filter_height"`
	PerFilterFile uint32 `json:"entries_per_filter_file"`
}

type cdn struct {
	base    string
	genesis string
	client  *http.Client
	log     *slog.Logger

	mu     sync.Mutex
	status cdnStatus
	read   time.Time
	// The files of filters fetched, or that failed, by their first block.
	done map[uint32]bool
	// The files being fetched, closed once stored or failed.
	fetching map[uint32]chan struct{}
	// Held while a file is fetched, [cdnFetches] at most at once: what a
	// server sends is held in memory until stored.
	slots chan struct{}
}

// newCDN is the server at base, if it follows the chain of params, reached
// through proxy if set.
func newCDN(base string, params *chaincfg.Params, proxy *Proxy, log *slog.Logger) (*cdn, error) {
	c := &cdn{
		base:     strings.TrimRight(base, "/"),
		genesis:  params.GenesisHash.String(),
		client:   httpClient(proxy, fileTimeout),
		log:      log,
		done:     make(map[uint32]bool),
		fetching: make(map[uint32]chan struct{}),
		slots:    make(chan struct{}, cdnFetches),
	}
	if err := c.refresh(); err != nil {
		return nil, err
	}
	return c, nil
}

// refresh reads the server's status again.
func (c *cdn) refresh() error {
	ctx, cancel := context.WithTimeout(context.Background(), statusTimeout)
	defer cancel()
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, c.base+"/status", nil)
	if err != nil {
		return err
	}
	resp, err := c.client.Do(req)
	if err != nil {
		return fmt.Errorf("reading the status of %s: %w", c.base, err)
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("the status of %s: HTTP %d", c.base, resp.StatusCode)
	}
	var status cdnStatus
	if err := json.NewDecoder(io.LimitReader(resp.Body, 1<<16)).Decode(&status); err != nil {
		return fmt.Errorf("the status of %s: %w", c.base, err)
	}
	if status.Genesis != c.genesis {
		return fmt.Errorf("%s follows another genesis", c.base)
	}
	if status.PerFilterFile == 0 || status.PerFilterFile > maxFiltersPerFile {
		return fmt.Errorf("%s names an invalid filter file size", c.base)
	}
	if c.status.PerFilterFile != 0 && status.PerFilterFile != c.status.PerFilterFile {
		return fmt.Errorf("%s changed its filter file size", c.base)
	}
	c.status, c.read = status, time.Now()
	return nil
}

// prefetch stores in cs the filters of the file holding the block at
// height, checked, unless done already, sealed by the server yet, or past
// the filter headers cs holds. Failures are logged: the peers serve then.
// The file being fetched is waited for; the others are not: none is
// fetched holding the lock.
func (c *cdn) prefetch(cs *neutrino.ChainService, height uint32) {
	tip := func() (uint32, error) {
		_, tip, err := cs.RegFilterHeaders.ChainTip()
		return tip, err
	}
	first, per, fetched, wait := c.begin(height, tip)
	if wait != nil {
		<-wait
		return
	}
	if fetched == nil {
		return
	}
	started := time.Now()
	err := c.filters(cs, first, per)
	c.end(first, fetched)
	if err != nil {
		c.log.Warn("block-dn filters, asking peers", "first", first, "err", err)
		return
	}
	c.log.Debug("block-dn filters stored", "first", first, "count", per,
		"took", time.Since(started))
}

// begin takes the file holding the block at height to fetch, as prefetch
// does, tip the height of the filter headers held: its first block and
// size, and a channel to close once done ([cdn.end]); or the channel of
// the fetch of it under way, to wait for; or neither, nothing to fetch.
func (c *cdn) begin(height uint32, tip func() (uint32, error)) (
	first, per uint32, fetched, wait chan struct{},
) {
	c.mu.Lock()
	defer c.mu.Unlock()
	per = c.status.PerFilterFile
	first = height / per * per
	last := first + per - 1
	if uint64(first)+uint64(per)-1 > uint64(^uint32(0)) {
		return first, per, nil, nil
	}
	if wait := c.fetching[first]; wait != nil {
		return first, per, nil, wait
	}
	if c.done[first] {
		return first, per, nil, nil
	}
	if last > c.status.BestFilter && time.Since(c.read) > statusEvery {
		if err := c.refresh(); err != nil {
			c.log.Warn("block-dn status", "err", err)
		}
	}
	if last > c.status.BestFilter {
		return first, per, nil, nil
	}
	if held, err := tip(); err != nil || held < last {
		return first, per, nil, nil
	}
	select {
	case c.slots <- struct{}{}:
	default:
		return first, per, nil, nil
	}
	c.done[first] = true
	fetched = make(chan struct{})
	c.fetching[first] = fetched
	return first, per, fetched, nil
}

// end marks the fetch of the file from block first, begun with fetched,
// over: those waiting for it go on.
func (c *cdn) end(first uint32, fetched chan struct{}) {
	c.mu.Lock()
	delete(c.fetching, first)
	<-c.slots
	c.mu.Unlock()
	close(fetched)
}

// filters fetches the file of count filters from block first, checks each
// against its filter header as it comes and stores them all, or none:
// only filters of the chain are held, one more read at a time.
func (c *cdn) filters(cs *neutrino.ChainService, first, count uint32) error {
	resp, err := c.client.Get(fmt.Sprintf("%s/filters/%d", c.base, first))
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return fmt.Errorf("HTTP %d", resp.StatusCode)
	}
	var prev chainhash.Hash
	if first > 0 {
		header, err := cs.RegFilterHeaders.FetchHeaderByHeight(first - 1)
		if err != nil {
			return err
		}
		prev = *header
	}
	data := make([]*filterdb.FilterData, 0, count)
	body := io.LimitReader(resp.Body, maxFilterFile)
	err = readFilters(body, count, func(i uint32, raw []byte) error {
		height := first + i
		filter, err := gcs.FromNBytes(builder.DefaultP, builder.DefaultM, raw)
		if err != nil {
			return fmt.Errorf("the filter of block %d: %w", height, err)
		}
		header, err := builder.MakeHeaderForFilter(filter, prev)
		if err != nil {
			return err
		}
		want, err := cs.RegFilterHeaders.FetchHeaderByHeight(height)
		if err != nil {
			return err
		}
		if header != *want {
			return fmt.Errorf("the filter of block %d does not match its header", height)
		}
		hash, err := cs.GetBlockHash(int64(height))
		if err != nil {
			return err
		}
		data = append(data, &filterdb.FilterData{
			Filter:    filter,
			BlockHash: hash,
			Type:      filterdb.RegularFilter,
		})
		prev = header
		return nil
	})
	if err != nil {
		return err
	}
	return cs.FilterDB.PutFilters(data...)
}

// readFilters reads count filters from r, each after its length as a
// Bitcoin CompactSize, of at most [maxFilter] bytes, and nothing after
// them, handing each to each as read: its error stops the reading.
func readFilters(r io.Reader, count uint32, each func(i uint32, raw []byte) error) error {
	if count > maxFiltersPerFile {
		return errors.New("invalid filter count")
	}
	in := bufio.NewReader(r)
	for i := uint32(0); i < count; i++ {
		size, err := compactSize(in)
		if err != nil {
			return fmt.Errorf("filter %d: %w", i, err)
		}
		if size > maxFilter {
			return fmt.Errorf("filter %d is too large", i)
		}
		raw := make([]byte, size)
		if _, err := io.ReadFull(in, raw); err != nil {
			return fmt.Errorf("filter %d is cut short: %w", i, err)
		}
		if err := each(i, raw); err != nil {
			return err
		}
	}
	switch _, err := in.ReadByte(); {
	case err == nil:
		return fmt.Errorf("more than %d filters", count)
	case errors.Is(err, io.EOF):
		return nil
	default:
		return err
	}
}

// compactSize reads a Bitcoin CompactSize from r.
func compactSize(r *bufio.Reader) (uint64, error) {
	first, err := r.ReadByte()
	if err != nil {
		return 0, fmt.Errorf("no length: %w", err)
	}
	width := map[byte]int{0xfd: 2, 0xfe: 4, 0xff: 8}[first]
	if width == 0 {
		return uint64(first), nil
	}
	var buf [8]byte
	if _, err := io.ReadFull(r, buf[:width]); err != nil {
		return 0, fmt.Errorf("a length cut short: %w", err)
	}
	var v uint64
	for i := width - 1; i >= 0; i-- {
		v = v<<8 | uint64(buf[i])
	}
	return v, nil
}
