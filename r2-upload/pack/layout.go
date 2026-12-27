package pack

import (
	"encoding/binary"
	"encoding/hex"
	"fmt"
	"math"
	"math/bits"
	"path"
	"slices"
	"strings"
	"unicode/utf16"
)

// The Finder keeps how a disk image looks (window, icon places, background picture) in a .DS_Store file. Writing that file
// here means no Finder window is opened and no script drives the Finder. The bytes are those of the layout every app already has.

const (
	iconSize                  = 128
	windowWidth, windowHeight = 660, 400
)

var (
	appPlace          = [2]uint32{158, 231}
	applicationsPlace = [2]uint32{492, 231}
)

// macEpoch is how many seconds before 1970 these files start counting: 1 January 1904.
const macEpoch = 2082844800

// node is what an alias records of a file: its number on the volume and when it was made.
type node struct {
	number  uint32
	seconds int64
	nanos   int64
}

func (n node) date() uint32 { return uint32(n.seconds + macEpoch) }
func (n node) fineDate() uint64 {
	return uint64(n.seconds+macEpoch)<<16 | uint64(n.nanos)<<16/1e9
}

func be16(n int) []byte    { return binary.BigEndian.AppendUint16(nil, uint16(n)) }
func be32(n uint32) []byte { return binary.BigEndian.AppendUint32(nil, n) }

func utf16be(text string) []byte {
	var out []byte
	for _, unit := range utf16.Encode([]rune(text)) {
		out = binary.BigEndian.AppendUint16(out, unit)
	}
	return out
}

func utf16length(text string) int { return len(utf16.Encode([]rune(text))) }

// alias points the Finder at the background picture. relative is its path on the volume, such as .background/background.tiff.
func alias(mount, volume, relative string, root, folder, file node) []byte {
	header := make([]byte, 150)
	header[7] = 2
	name := func(text string, at, size int) {
		n := copy(header[at+1:at+size], text)
		header[at] = byte(n)
	}
	put := binary.BigEndian.PutUint32
	name(volume, 10, 28)
	put(header[38:], root.date())
	copy(header[42:], "H+")
	put(header[46:], folder.number)
	name(path.Base(relative), 50, 64)
	put(header[114:], file.number)
	put(header[118:], file.date())
	put(header[130:], 0xffffffff)
	tag := func(code int, content []byte) {
		header = append(append(append(header, be16(code)...), be16(len(content))...), content...)
		if len(content)%2 == 1 {
			header = append(header, 0)
		}
	}
	wide := func(text string) []byte { return append(be16(utf16length(text)), utf16be(text)...) }
	fine := func(n node) []byte { return binary.BigEndian.AppendUint64(nil, n.fineDate()) }
	tag(0, []byte(path.Base(path.Dir(relative))))
	tag(16, fine(root))
	tag(17, fine(file))
	tag(1, be32(folder.number))
	tag(2, []byte(volume+":"+strings.ReplaceAll(relative, "/", ":\x00")))
	tag(14, wide(path.Base(relative)))
	tag(15, wide(volume))
	tag(18, []byte("/"+relative))
	tag(19, []byte(mount))
	header = append(header, 0xff, 0xff, 0, 0)
	binary.BigEndian.PutUint16(header[4:], uint16(len(header)))
	return header
}

type entry struct {
	key   string
	value any // string, bool, int, float64 or []byte
}

// binaryPlist writes one flat dictionary.
func binaryPlist(entries []entry) []byte {
	sized := func(kind byte, length int) []byte {
		if length < 15 {
			return []byte{kind | byte(length)}
		}
		return append([]byte{kind | 15, 0x12}, be32(uint32(length))...)
	}
	text := func(s string) []byte { return append(sized(0x60, utf16length(s)), utf16be(s)...) }
	objects := [][]byte{sized(0xd0, len(entries))}
	for i := range 2 * len(entries) {
		objects[0] = append(objects[0], byte(i+1))
	}
	for _, e := range entries {
		objects = append(objects, text(e.key))
	}
	for _, e := range entries {
		switch v := e.value.(type) {
		case string:
			objects = append(objects, text(v))
		case []byte:
			objects = append(objects, append(sized(0x40, len(v)), v...))
		case bool:
			objects = append(objects, []byte{map[bool]byte{false: 8, true: 9}[v]})
		case int:
			objects = append(objects, binary.BigEndian.AppendUint64([]byte{0x13}, uint64(v)))
		case float64:
			objects = append(objects, binary.BigEndian.AppendUint64([]byte{0x23}, math.Float64bits(v)))
		default:
			panic(fmt.Sprintf("binaryPlist cannot write %T", v))
		}
	}
	out := []byte("bplist00")
	var offsets []int
	for _, object := range objects {
		offsets = append(offsets, len(out))
		out = append(out, object...)
	}
	end, width := len(out), 1
	if end >= 256 {
		width = 2
	}
	for _, offset := range offsets {
		out = append(out, be32(uint32(offset))[4-width:]...)
	}
	trailer := make([]byte, 32)
	trailer[6], trailer[7] = byte(width), 1
	binary.BigEndian.PutUint64(trailer[8:], uint64(len(objects)))
	binary.BigEndian.PutUint64(trailer[24:], uint64(end))
	return append(out, trailer...)
}

// dsStore writes the .DS_Store for a disk image that shows one app and the Applications folder.
func dsStore(app string, picture []byte) []byte {
	type record struct {
		name, code string
		content    []byte
	}
	var records []record
	add := func(name, code, kind string, content []byte) {
		if kind == "blob" {
			content = append(be32(uint32(len(content))), content...)
		}
		head := append(be32(uint32(utf16length(name))), utf16be(name)...)
		records = append(records, record{name, code, append(append(head, code+kind...), content...)})
	}
	add(".", "vSrn", "long", be32(1))
	add(".", "icvl", "type", []byte("icnv"))
	add(".", "bwsp", "blob", binaryPlist([]entry{
		{"ShowStatusBar", false}, {"ShowToolbar", false}, {"ShowTabView", false}, {"ShowPathbar", false}, {"ShowSidebar", false},
		{"ContainerShowSidebar", false}, {"PreviewPaneVisibility", false}, {"SidebarWidth", 0},
		{"WindowBounds", fmt.Sprintf("{{100, 100}, {%d, %d}}", windowWidth, windowHeight)},
	}))
	look := []entry{
		{"viewOptionsVersion", 1}, {"backgroundType", 0},
		{"backgroundColorRed", 1.0}, {"backgroundColorGreen", 1.0}, {"backgroundColorBlue", 1.0},
		{"gridOffsetX", 0.0}, {"gridOffsetY", 0.0}, {"gridSpacing", 100.0}, {"arrangeBy", "none"}, {"showIconPreview", true},
		{"showItemInfo", false}, {"labelOnBottom", true}, {"textSize", 16.0}, {"iconSize", float64(iconSize)},
		{"scrollPositionX", 0.0}, {"scrollPositionY", 0.0},
	}
	if picture != nil {
		look[1].value = 2
		look = append(look, entry{"backgroundImageAlias", picture})
	}
	add(".", "icvp", "blob", binaryPlist(look))
	for name, place := range map[string][2]uint32{app: appPlace, "Applications": applicationsPlace} {
		add(name, "Iloc", "blob", slices.Concat(be32(place[0]), be32(place[1]), be32(0xffffffff), be32(0xffff0000)))
	}
	slices.SortFunc(records, func(a, b record) int {
		if by := strings.Compare(strings.ToLower(a.name), strings.ToLower(b.name)); by != 0 {
			return by
		}
		return strings.Compare(a.code, b.code)
	})
	leaf := append(be32(0), be32(uint32(len(records)))...)
	for _, r := range records {
		leaf = append(leaf, r.content...)
	}

	// The file is a table of blocks, each a power of two long: the root block, the header block, and one page of records.
	power := max(12, bits.Len(uint(len(leaf)-1)))
	page := 1 << power
	out := make([]byte, 2*page+4)
	space, _ := hex.DecodeString("0000100c000000870000200b00000000")
	copy(out, slices.Concat(be32(1), []byte("Bud1"), be32(2048), be32(2048), be32(2048), space))
	copy(out[36:], slices.Concat(be32(2), be32(0), be32(uint32(len(records))), be32(1), be32(uint32(page))))
	root := slices.Concat(be32(3), be32(0), be32(2048|11), be32(32|5), be32(uint32(page|power)))
	root = append(root, make([]byte, 1032-len(root))...)
	root = append(root, slices.Concat(be32(1), []byte{4}, []byte("DSDB"), be32(1))...)
	for p := range 32 {
		if p >= 6 && p <= 10 || p >= 12 && p != power && p <= 30 {
			root = append(root, append(be32(1), be32(1<<p)...)...)
		} else {
			root = append(root, be32(0)...)
		}
	}
	copy(out[2052:], root)
	copy(out[page+4:], leaf)
	return out
}
