package capturejourney

import (
	"bytes"
	"errors"
	"fmt"
	"hash/fnv"
	"image"
	"image/color"
	"image/png"
)

// pngStats are colour statistics of a decoded PNG.
type pngStats struct {
	Width, Height int
	// VisibleFraction is the fraction of pixels with alpha above zero.
	VisibleFraction float64
	// Distinct counts RGBA values, up to 4096.
	Distinct int
}

// isBlank: almost nothing visible, or fewer than minDistinct colours.
func (s pngStats) isBlank(minDistinct int) bool {
	return s.VisibleFraction < 0.02 || s.Distinct < minDistinct
}

// toJSON is {width, height, visible_fraction, distinct_colours}.
func (s pngStats) toJSON() map[string]any {
	return map[string]any{
		"width": s.Width, "height": s.Height,
		"visible_fraction": s.VisibleFraction, "distinct_colours": s.Distinct,
	}
}

// pixel is the 8-bit straight-alpha value of one pixel; 16-bit samples keep their high byte.
// The generic colour conversion premultiplies, which would merge colours under low alpha.
func pixel(c color.Color) color.NRGBA {
	switch v := c.(type) {
	case color.NRGBA:
		return v
	case color.NRGBA64:
		return color.NRGBA{R: uint8(v.R >> 8), G: uint8(v.G >> 8), B: uint8(v.B >> 8), A: uint8(v.A >> 8)}
	}
	return color.NRGBAModel.Convert(c).(color.NRGBA)
}

// analysePng decodes a PNG and measures it. A PNG that does not decode is an error, never a pass.
func analysePng(data []byte) (pngStats, error) {
	img, err := png.Decode(bytes.NewReader(data))
	if err != nil {
		return pngStats{}, fmt.Errorf("PNG decode: %w", err)
	}
	b := img.Bounds()
	total := b.Dx() * b.Dy()
	if total == 0 {
		return pngStats{}, errors.New("PNG has no pixels")
	}
	at := func(x, y int) color.NRGBA { return pixel(img.At(x, y)) }
	if direct, ok := img.(*image.NRGBA); ok {
		at = direct.NRGBAAt
	}
	seen := map[color.NRGBA]struct{}{}
	visible := 0
	for y := b.Min.Y; y < b.Max.Y; y++ {
		for x := b.Min.X; x < b.Max.X; x++ {
			px := at(x, y)
			if px.A > 0 {
				visible++
			}
			if len(seen) < 4096 {
				seen[px] = struct{}{}
			}
		}
	}
	return pngStats{
		Width: b.Dx(), Height: b.Dy(),
		VisibleFraction: float64(visible) / float64(total),
		Distinct:        len(seen),
	}, nil
}

// fnv64 is FNV-1a 64, to tell whether two captures are byte-identical.
func fnv64(data []byte) uint64 {
	h := fnv.New64a()
	h.Write(data) // hash.Hash: Write never returns an error
	return h.Sum64()
}
