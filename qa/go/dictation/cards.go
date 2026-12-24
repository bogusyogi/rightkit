package dictation

import (
	"fmt"
	"strings"
	"testing"
	"time"

	"github.com/bogusyogi/rightkit/qa/go/appdriver"
	"github.com/bogusyogi/rightkit/qa/go/liveapp"
	"github.com/bogusyogi/rightkit/qa/go/owner"
)

// CardGrid is where an app's speech-model cards keep their parts. Grid matches the grid whose children
// are the cards. LanguageIntro is appended to LanguageBlock; every other selector to a card's.
type CardGrid struct {
	Grid string
	// Block holds the title and summary spans and, with Header, selects the card.
	Block, Header                string
	Status, Detail               string
	ChipRow                      string
	LanguageBlock, LanguageIntro string
	Overlay, Alert               string
	// Banner is the text of the notice that offers another model.
	Banner string
}

// Chip is one language chip of a card.
type Chip struct {
	Button   bool
	Text     string
	Pressed  *string
	Disabled bool
}

// Card is what one model card shows.
type Card struct {
	Title            string
	Summary          string
	Status           string
	StatusButtons    []string
	Detail           string
	Selectable       bool
	Pressed          *string
	SelectDisabled   *bool
	Chips            []Chip
	HasLanguageBlock bool
	LanguageIntro    *string
	Overlay          bool
	Alerts           uint64
}

// Cards is the grid as shown: its cards, the note under it and whether the banner shows.
type Cards struct {
	Cards    []Card
	Footnote string
	Banner   bool
}

func isDisabled(m owner.DomMatch) bool {
	return m.State.Disabled != nil && *m.State.Disabled
}

func textOr(s appdriver.Doer, css string) (string, error) {
	text, err := appdriver.TextOf(s, css)
	if err != nil || text == nil {
		return "", err
	}
	return *text, nil
}

func buttonTexts(s appdriver.Doer, css string) ([]string, error) {
	found, err := appdriver.All(s, css)
	if err != nil {
		return nil, err
	}
	texts := make([]string, 0, len(found))
	for _, b := range found {
		texts = append(texts, liveapp.Norm(b.Text))
	}
	return texts, nil
}

func attrPointer(m *owner.DomMatch, name string) *string {
	if m == nil {
		return nil
	}
	value, ok := m.Attr(name)
	if !ok {
		return nil
	}
	return &value
}

// WaitReady fails the test unless, in time, the grid holds cards cards and its text lacks busy.
func (g CardGrid) WaitReady(t owner.TB, s appdriver.Doer, cards uint64, busy string, within time.Duration) {
	t.Helper()
	liveapp.WaitUntil(t, "the model card grid is ready", within, func() (struct{}, bool, error) {
		shown, err := appdriver.Count(s, g.Grid+" > *")
		if err != nil || shown != cards {
			return struct{}{}, false, err
		}
		text, err := textOr(s, g.Grid)
		return struct{}{}, err == nil && !strings.Contains(text, busy), err
	})
}

func (g CardGrid) card(s appdriver.Doer, n int) (Card, error) {
	var out Card
	card := fmt.Sprintf("%s > :nth-child(%d)", g.Grid, n)
	block := card + g.Block
	status := card + g.Status
	spans, err := appdriver.All(s, block+" span")
	if err != nil {
		return out, err
	}
	spanText := func(i int) string {
		if i < len(spans) {
			return liveapp.Norm(spans[i].Text)
		}
		return ""
	}
	blockEl, err := appdriver.First(s, block)
	if err != nil {
		return out, err
	}
	headers, err := appdriver.Count(s, card+g.Header)
	if err != nil {
		return out, err
	}
	selectable := headers > 0
	chipRow := card + g.ChipRow
	total, err := appdriver.Count(s, chipRow+" > *")
	if err != nil {
		return out, err
	}
	var chips []Chip
	for i := 1; i <= int(total); i++ {
		at := fmt.Sprintf("%s > :nth-child(%d)", chipRow, i)
		el, err := appdriver.First(s, at)
		if err != nil {
			return out, err
		}
		buttons, err := appdriver.Count(s, fmt.Sprintf("%s > button:nth-child(%d)", chipRow, i))
		if err != nil {
			return out, err
		}
		chip := Chip{Button: buttons > 0, Pressed: attrPointer(el, "aria-pressed")}
		if el != nil {
			chip.Text = liveapp.Norm(el.Text)
			chip.Disabled = isDisabled(*el)
		}
		chips = append(chips, chip)
	}
	lang := card + g.LanguageBlock
	out.Title = spanText(0)
	out.Summary = spanText(1)
	if out.Status, err = textOr(s, status); err != nil {
		return out, err
	}
	if out.StatusButtons, err = buttonTexts(s, status+" button"); err != nil {
		return out, err
	}
	if out.Detail, err = textOr(s, card+g.Detail); err != nil {
		return out, err
	}
	out.Selectable = selectable
	out.Pressed = attrPointer(blockEl, "aria-pressed")
	if blockEl != nil && selectable {
		disabled := isDisabled(*blockEl)
		out.SelectDisabled = &disabled
	}
	out.Chips = chips
	languages, err := appdriver.Count(s, lang)
	if err != nil {
		return out, err
	}
	out.HasLanguageBlock = languages > 0
	if out.LanguageIntro, err = appdriver.TextOf(s, lang+g.LanguageIntro); err != nil {
		return out, err
	}
	live, err := appdriver.Count(s, card+g.Overlay)
	if err != nil {
		return out, err
	}
	out.Overlay = live > 0
	if out.Alerts, err = appdriver.Count(s, card+g.Alert); err != nil {
		return out, err
	}
	return out, nil
}

// Read reads the grid; a page without cards fails the test.
func (g CardGrid) Read(t testing.TB, s appdriver.Doer) (Cards, error) {
	t.Helper()
	var out Cards
	total, err := appdriver.Count(s, g.Grid+" > *")
	if err != nil {
		return out, err
	}
	if total == 0 {
		t.Fatalf("the model card grid %s is not on the page", g.Grid)
	}
	for n := 1; n <= int(total); n++ {
		card, err := g.card(s, n)
		if err != nil {
			return out, err
		}
		out.Cards = append(out.Cards, card)
	}
	if out.Footnote, err = textOr(s, g.Grid+" + *"); err != nil {
		return out, err
	}
	body, err := appdriver.BodyText(s)
	if err != nil {
		return out, err
	}
	out.Banner = strings.Contains(body, g.Banner)
	return out, nil
}
