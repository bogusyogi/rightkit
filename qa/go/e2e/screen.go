package e2e

import (
	"regexp"
	"strconv"
	"strings"
)

var screenToken = regexp.MustCompile("\x1b\\[([0-9;?]*)[ -/]*([A-Za-z@])|\x1b\\][^\x07\x1b]*(?:\x07|\x1b\\\\)|\x1b[()][0-9A-Za-z]|\x1b([=>78DEM])|([\r\n\b])|([^\x1b\r\n\b]+)")

func RenderScreen(seen []byte, rows, cols int) []string {
	return RenderState(seen, rows, cols).Lines
}

type ScreenState struct {
	Lines      []string
	Scrollback []string
	CursorRow  int
	CursorCol  int
}

func RenderState(seen []byte, rows, cols int) ScreenState {
	blank := func() []rune {
		line := make([]rune, cols)
		for i := range line {
			line[i] = ' '
		}
		return line
	}
	grid := make([][]rune, rows)
	for i := range grid {
		grid[i] = blank()
	}
	var saved [][]rune
	savedRow, savedCol := 0, 0
	row, col := 0, 0
	top, bot := 0, rows-1
	inAlt := false
	markRow, markCol := 0, 0
	text := strings.ToValidUTF8(string(seen), "�")

	var scrollback []string

	scrollUp := func(count int) {
		for i := 0; i < min(count, bot-top+1); i++ {
			if top == 0 && !inAlt {
				scrollback = append(scrollback, strings.TrimRight(string(grid[0]), " "))
			}
			copy(grid[top:bot], grid[top+1:bot+1])
			grid[bot] = blank()
		}
	}
	scrollDown := func(count int) {
		for i := 0; i < min(count, bot-top+1); i++ {
			copy(grid[top+1:bot+1], grid[top:bot])
			grid[top] = blank()
		}
	}
	lineFeed := func() {
		if row == bot {
			scrollUp(1)
		} else if row < rows-1 {
			row++
		}
	}
	clampRow := func(v int) int { return max(0, min(rows-1, v)) }
	clampCol := func(v int) int { return max(0, min(cols-1, v)) }

	for _, m := range screenToken.FindAllStringSubmatchIndex(text, -1) {
		group := func(i int) (string, bool) {
			if m[2*i] < 0 {
				return "", false
			}
			return text[m[2*i]:m[2*i+1]], true
		}
		params, _ := group(1)
		final, hasFinal := group(2)
		esc, hasEsc := group(3)
		ctl, hasCtl := group(4)
		chunk, hasChunk := group(5)
		if hasEsc {
			switch esc {
			case "7":
				markRow, markCol = row, col
			case "8":
				row, col = markRow, markCol
			case "D":
				lineFeed()
			case "E":
				lineFeed()
				col = 0
			case "M":
				if row == top {
					scrollDown(1)
				} else if row > 0 {
					row--
				}
			}
			continue
		}
		if hasFinal {
			if strings.HasPrefix(params, "?") {
				alt := false
				for _, p := range strings.Split(params[1:], ";") {
					if p == "1049" || p == "47" || p == "1047" {
						alt = true
					}
				}
				if (final == "h" || final == "l") && alt {
					if final == "h" && !inAlt {
						saved = make([][]rune, rows)
						for i := range grid {
							saved[i] = append([]rune(nil), grid[i]...)
						}
						savedRow, savedCol = row, col
						for i := range grid {
							grid[i] = blank()
						}
						top, bot = 0, rows-1
						inAlt = true
					} else if final == "l" && inAlt {
						grid = saved
						row, col = savedRow, savedCol
						top, bot = 0, rows-1
						inAlt = false
					}
				}
				continue
			}
			var nums []int
			if params != "" {
				for _, p := range strings.Split(params, ";") {
					v, _ := strconv.Atoi(p)
					nums = append(nums, v)
				}
			}
			arg := func(i, fallback int) int {
				if len(nums) > i && nums[i] != 0 {
					return nums[i]
				}
				return fallback
			}
			n := arg(0, 1)
			switch final {
			case "H", "f":
				row = clampRow(arg(0, 1) - 1)
				col = clampCol(arg(1, 1) - 1)
			case "A":
				row = max(0, row-n)
			case "B":
				row = min(rows-1, row+n)
			case "C":
				col = min(cols-1, col+n)
			case "D":
				col = max(0, col-n)
			case "G":
				col = clampCol(n - 1)
			case "d":
				row = clampRow(n - 1)
			case "r":
				newTop := arg(0, 1) - 1
				newBot := arg(1, rows) - 1
				if 0 <= newTop && newTop < newBot && newBot < rows {
					top, bot = newTop, newBot
				} else {
					top, bot = 0, rows-1
				}
				row, col = 0, 0
			case "L":
				if top <= row && row <= bot {
					for i := 0; i < min(n, bot-row+1); i++ {
						copy(grid[row+1:bot+1], grid[row:bot])
						grid[row] = blank()
					}
					col = 0
				}
			case "M":
				if top <= row && row <= bot {
					for i := 0; i < min(n, bot-row+1); i++ {
						copy(grid[row:bot], grid[row+1:bot+1])
						grid[bot] = blank()
					}
					col = 0
				}
			case "S":
				scrollUp(n)
			case "T":
				scrollDown(n)
			case "@":
				count := min(n, cols-col)
				line := grid[row]
				copy(line[col+count:], line[col:cols-count])
				for c := col; c < col+count; c++ {
					line[c] = ' '
				}
			case "P":
				count := min(n, cols-col)
				line := grid[row]
				copy(line[col:], line[col+count:])
				for c := cols - count; c < cols; c++ {
					line[c] = ' '
				}
			case "K":
				mode := 0
				if len(nums) > 0 {
					mode = nums[0]
				}
				lo, hi := col, cols
				if mode == 1 {
					lo, hi = 0, col+1
				} else if mode != 0 {
					lo, hi = 0, cols
				}
				for c := lo; c < min(hi, cols); c++ {
					grid[row][c] = ' '
				}
			case "J":
				mode := 0
				if len(nums) > 0 {
					mode = nums[0]
				}
				switch mode {
				case 2, 3:
					for i := range grid {
						grid[i] = blank()
					}
				case 0:
					for c := col; c < cols; c++ {
						grid[row][c] = ' '
					}
					for r := row + 1; r < rows; r++ {
						grid[r] = blank()
					}
				case 1:
					for c := 0; c < min(col+1, cols); c++ {
						grid[row][c] = ' '
					}
					for r := 0; r < row; r++ {
						grid[r] = blank()
					}
				}
			case "X":
				for c := col; c < min(cols, col+n); c++ {
					grid[row][c] = ' '
				}
			}
			continue
		}
		if hasCtl {
			switch ctl {
			case "\r":
				col = 0
			case "\n":
				lineFeed()
			case "\b":
				col = max(0, col-1)
			}
			continue
		}
		if hasChunk {
			for _, ch := range chunk {
				if ch < ' ' {
					continue
				}
				if col >= cols {
					col = 0
					lineFeed()
				}
				grid[row][col] = ch
				col++
			}
		}
	}
	lines := make([]string, rows)
	for i, line := range grid {
		lines[i] = strings.TrimRight(string(line), " ")
	}
	return ScreenState{Lines: lines, Scrollback: scrollback, CursorRow: row, CursorCol: col}
}
