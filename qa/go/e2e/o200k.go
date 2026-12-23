package e2e

import (
	"bufio"
	"crypto/sha256"
	"encoding/base64"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"regexp"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"sync"
	"unicode/utf8"
)

// ErrNoO200kRanks reports that cargo's registry holds no o200k_base rank file.
var ErrNoO200kRanks = errors.New("no o200k_base rank file")

const o200kRanksSHA256 = "446a9538cb6c348e3516120d7c08b09f57c36495e2acfffe59a5bf8b0cfb1a2d"

const o200kWhiteSpace = `\t\n\x{0B}\f\r \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}`

var o200kPiece = regexp.MustCompile(`[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?` +
	`|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?` +
	`|\p{N}{1,3}` +
	`| ?[^` + o200kWhiteSpace + `\p{L}\p{N}]+[\r\n/]*` +
	`|[` + o200kWhiteSpace + `]*[\r\n]+` +
	`|([` + o200kWhiteSpace + `]+)`)

var (
	o200kMutex  sync.Mutex
	o200kLoaded = map[string]map[string]int{}
)

// CountO200k counts the o200k_base tokens of text, independently of the
// product under test. The vocabulary is the one shipped in the tiktoken-rs
// crate of the given version in cargo's registry (CARGO_HOME, else the home
// folder), and it is refused unless its digest is the published one.
func CountO200k(text, tiktokenRsVersion string) (int, error) {
	ranks, err := o200kRanks(tiktokenRsVersion)
	if err != nil {
		return 0, err
	}
	count := 0
	for _, piece := range o200kPieces(text) {
		if _, ok := ranks[piece]; ok {
			count++
			continue
		}
		count += bytePairCount(piece, ranks)
	}
	return count, nil
}

func o200kRankFile(version string) (string, error) {
	cargoHome := os.Getenv("CARGO_HOME")
	if cargoHome == "" {
		homeKey := "HOME"
		if runtime.GOOS == "windows" {
			homeKey = "USERPROFILE"
		}
		home := os.Getenv(homeKey)
		if home == "" {
			return "", fmt.Errorf("%w: neither CARGO_HOME nor %s is set", ErrNoO200kRanks, homeKey)
		}
		cargoHome = filepath.Join(home, ".cargo")
	}
	pattern := filepath.Join(cargoHome, "registry", "src", "*", "tiktoken-rs-"+version, "assets", "o200k_base.tiktoken")
	matches, err := filepath.Glob(pattern)
	if err != nil {
		return "", err
	}
	sort.Strings(matches)
	for _, match := range matches {
		if IsFile(match) {
			return match, nil
		}
	}
	return "", fmt.Errorf("%w at %s", ErrNoO200kRanks, pattern)
}

func o200kRanks(version string) (map[string]int, error) {
	path, err := o200kRankFile(version)
	if err != nil {
		return nil, err
	}
	o200kMutex.Lock()
	defer o200kMutex.Unlock()
	if ranks, ok := o200kLoaded[path]; ok {
		return ranks, nil
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, fmt.Errorf("read o200k ranks: %w", err)
	}
	defer file.Close()
	ranks := make(map[string]int, 200_000)
	digest := sha256.New()
	scanner := bufio.NewScanner(io.TeeReader(file, digest))
	scanner.Buffer(make([]byte, 64*1024), 1024*1024)
	for scanner.Scan() {
		line := strings.TrimSuffix(scanner.Text(), "\r")
		raw, rankText, found := strings.Cut(line, " ")
		if !found {
			return nil, fmt.Errorf("read o200k ranks: malformed line %q in %s", line, path)
		}
		token, err := base64.StdEncoding.DecodeString(raw)
		if err != nil {
			return nil, fmt.Errorf("read o200k ranks: %w", err)
		}
		rank, err := strconv.ParseUint(rankText, 10, 32)
		if err != nil {
			return nil, fmt.Errorf("read o200k ranks: %w", err)
		}
		ranks[string(token)] = int(rank)
	}
	if err := scanner.Err(); err != nil {
		return nil, fmt.Errorf("read o200k ranks: %w", err)
	}
	if fmt.Sprintf("%x", digest.Sum(nil)) != o200kRanksSHA256 {
		return nil, fmt.Errorf("o200k_base rank file %s differs from the pinned vocabulary", path)
	}
	o200kLoaded[path] = ranks
	return ranks, nil
}

func bytePairCount(piece string, ranks map[string]int) int {
	if len(piece) == 1 {
		return 1
	}
	bounds := make([]int, len(piece)+1)
	for i := range bounds {
		bounds[i] = i
	}
	for {
		best, at := -1, -1
		for i := 0; i+2 < len(bounds); i++ {
			if rank, ok := ranks[piece[bounds[i]:bounds[i+2]]]; ok && (at < 0 || rank < best) {
				best, at = rank, i
			}
		}
		if at < 0 {
			break
		}
		bounds = append(bounds[:at+1], bounds[at+2:]...)
	}
	return len(bounds) - 1
}

// o200kPieces splits text as tiktoken's pattern does. The last alternative
// stands in for its `\s+(?!\S)` lookahead: a run of white space before more
// text gives up its last character to the next piece.
func o200kPieces(text string) []string {
	var pieces []string
	for pos := 0; pos < len(text); {
		rest := text[pos:]
		loc := o200kPiece.FindStringSubmatchIndex(rest)
		if loc == nil {
			break
		}
		start, end := loc[0], loc[1]
		if loc[2] >= 0 && end < len(rest) {
			_, size := utf8.DecodeLastRuneInString(rest[start:end])
			if end-size > start {
				end -= size
			}
		}
		pieces = append(pieces, rest[start:end])
		pos += end
	}
	return pieces
}
