package ios

import (
	"bytes"
	"encoding/binary"
	"errors"
	"fmt"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

// EvidenceOptions says what a screenshot evidence list must prove.
type EvidenceOptions struct {
	RequiredStates []string
	// MaxAgeMinutes, when set, limits the age of the newest screenshot.
	MaxAgeMinutes *float64
	// SystemOverlayDarkRatio is the largest allowed excess of dark pixels in the top 8% over the band
	// under it; 0.18 when nil.
	SystemOverlayDarkRatio *float64
	// Now is in seconds since the epoch; the clock when nil.
	Now *float64
	// Dir is what relative screenshot paths start from; the working directory when "".
	Dir string
}

// EvidenceReport is the verdict on a screenshot evidence list.
type EvidenceReport struct {
	Passes   bool     `json:"passes"`
	Problems []string `json:"problems"`
}

type rgba struct {
	width, height int
	data          []byte
}

// decodePNG reads an 8-bit, non-interlaced, non-palette PNG and refuses anything else.
func decodePNG(data []byte) (rgba, error) {
	var none rgba
	if len(data) < 8 || string(data[:8]) != "\x89PNG\r\n\x1a\n" {
		return none, errors.New("not a PNG file")
	}
	var header []byte
	for offset := 8; offset+8 <= len(data); {
		length := int64(binary.BigEndian.Uint32(data[offset:]))
		kind := string(data[offset+4 : offset+8])
		if length > int64(len(data)-offset-8) {
			return none, errors.New("truncated PNG chunk")
		}
		body := data[offset+8 : offset+8+int(length)]
		if kind == "IHDR" {
			header = body
		} else if kind == "IEND" {
			break
		}
		offset += 12 + int(length)
	}
	if len(header) < 13 {
		return none, errors.New("PNG has no IHDR chunk")
	}
	depth, colour, interlace := header[8], header[9], header[12]
	if (colour != 0 && colour != 2 && colour != 4 && colour != 6) || depth != 8 || interlace != 0 {
		return none, fmt.Errorf("unsupported PNG: colour type %d, bit depth %d, interlace %d", colour, depth, interlace)
	}
	if binary.BigEndian.Uint32(header) == 0 || binary.BigEndian.Uint32(header[4:]) == 0 {
		return none, errors.New("PNG has no pixels")
	}
	decoded, err := png.Decode(bytes.NewReader(data))
	if err != nil {
		return none, err
	}
	bounds := decoded.Bounds()
	out := rgba{width: bounds.Dx(), height: bounds.Dy()}
	// The stored channel values are read as they are; alpha does not darken a pixel.
	switch img := decoded.(type) {
	case *image.NRGBA:
		out.data = img.Pix
	case *image.RGBA:
		out.data = img.Pix
	case *image.Gray:
		out.data = make([]byte, 0, len(img.Pix)*4)
		for _, v := range img.Pix {
			out.data = append(out.data, v, v, v, 255)
		}
	default:
		return none, fmt.Errorf("unsupported PNG: decoded as %T", decoded)
	}
	return out, nil
}

func darkRatio(img rgba, top, bottom int, threshold byte) float64 {
	dark := 0
	for y := top; y < bottom; y++ {
		for x := 0; x < img.width; x++ {
			at := (y*img.width + x) * 4
			if img.data[at] < threshold && img.data[at+1] < threshold && img.data[at+2] < threshold {
				dark++
			}
		}
	}
	total := img.width * (bottom - top)
	if total == 0 {
		return 0
	}
	return float64(dark) / float64(total)
}

// topOverlayDarkExcess is how much darker the top 8% is than the band under it, which usually means a
// call or Dynamic Island overlay is in the capture. A mostly dark screen (dark theme) reports 0.
func topOverlayDarkExcess(img rgba) float64 {
	if darkRatio(img, 0, img.height, 55) >= 0.5 {
		return 0
	}
	top := max(1, int(float64(img.height)*0.08))
	below := min(img.height, top*2)
	return max(0, darkRatio(img, 0, top, 35)-darkRatio(img, top, below, 35))
}

// CheckScreenshotEvidence judges {"screenshots":[{state,path,width,height,timestamp}]}.
func CheckScreenshotEvidence(evidence []byte, options EvidenceOptions) EvidenceReport {
	fail := func(format string, args ...any) EvidenceReport {
		return EvidenceReport{Problems: []string{fmt.Sprintf(format, args...)}}
	}
	// With no required state an empty list would pass.
	if len(options.RequiredStates) == 0 {
		return fail("no required screenshot states given")
	}
	parsed, _ := ParseJSON(evidence)
	root, _ := parsed.(*Object)
	screenshots, ok := root.Get("screenshots").([]any)
	if !ok {
		return fail("screenshot evidence has no screenshots list")
	}
	limit := 0.18
	if options.SystemOverlayDarkRatio != nil {
		limit = *options.SystemOverlayDarkRatio
	}
	seen := []string{}
	stamps := []float64{}
	for _, entry := range screenshots {
		item, _ := entry.(*Object)
		state, stateOK := item.Get("state").(string)
		path, pathOK := item.Get("path").(string)
		if !stateOK || !pathOK {
			return fail("invalid screenshot evidence item: %s", Stringify(entry, "", false))
		}
		file := path
		if !filepath.IsAbs(file) {
			file = filepath.Join(options.Dir, file)
		}
		var img rgba
		data, err := os.ReadFile(file)
		if err == nil {
			img, err = decodePNG(data)
		}
		if err != nil {
			return fail("screenshot %s is missing or not a readable PNG: %v", path, err)
		}
		width, widthOK := item.Get("width").(float64)
		height, heightOK := item.Get("height").(float64)
		if !widthOK || !heightOK || width != float64(img.width) || height != float64(img.height) {
			return fail("screenshot dimensions changed for %s: %dx%d", path, img.width, img.height)
		}
		if excess := topOverlayDarkExcess(img); excess > limit {
			return fail("possible system overlay in %s: top dark excess %s exceeds %s", state, jsFixed(excess, 3), jsNumber(limit))
		}
		seen = append(seen, state)
		if stamp, ok := item.Get("timestamp").(float64); ok {
			stamps = append(stamps, stamp)
		}
	}
	missing := []string{}
	for _, state := range options.RequiredStates {
		if !slices.Contains(seen, state) {
			missing = append(missing, state)
		}
	}
	if len(missing) > 0 {
		return fail("missing required screenshot states: %s", strings.Join(missing, ", "))
	}
	if options.MaxAgeMinutes != nil {
		if len(stamps) == 0 {
			return fail("screenshot evidence has no numeric timestamps")
		}
		now := float64(time.Now().UnixMilli()) / 1000
		if options.Now != nil {
			now = *options.Now
		}
		if age := (now - slices.Max(stamps)) / 60; age > *options.MaxAgeMinutes {
			return fail("the newest screenshot is %s minutes old, older than %s", jsFixed(age, 1), jsNumber(*options.MaxAgeMinutes))
		}
	}
	return EvidenceReport{Passes: true, Problems: []string{}}
}
