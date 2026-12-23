package webdriver

import (
	"fmt"
	"strconv"
	"strings"
	"time"
)

type By struct {
	Using string
	Value string
}

func (b By) String() string {
	return b.Using + " " + strconv.Quote(b.Value)
}

func AccessibilityID(id string) By {
	return By{Using: "accessibility id", Value: id}
}

func PredicateString(predicate string) By {
	return By{Using: "-ios predicate string", Value: predicate}
}

func ClassChain(chain string) By {
	return By{Using: "-ios class chain", Value: chain}
}

func XPath(expression string) By {
	return By{Using: "xpath", Value: expression}
}

func ClassName(name string) By {
	return By{Using: "class name", Value: name}
}

type ElementType string

const (
	Any             ElementType = "XCUIElementTypeAny"
	Button          ElementType = "XCUIElementTypeButton"
	StaticText      ElementType = "XCUIElementTypeStaticText"
	TextField       ElementType = "XCUIElementTypeTextField"
	SecureTextField ElementType = "XCUIElementTypeSecureTextField"
	SearchField     ElementType = "XCUIElementTypeSearchField"
	TextView        ElementType = "XCUIElementTypeTextView"
	Switch          ElementType = "XCUIElementTypeSwitch"
	NavigationBar   ElementType = "XCUIElementTypeNavigationBar"
	Alert           ElementType = "XCUIElementTypeAlert"
	Sheet           ElementType = "XCUIElementTypeSheet"
	Keyboard        ElementType = "XCUIElementTypeKeyboard"
	Other           ElementType = "XCUIElementTypeOther"
	Cell            ElementType = "XCUIElementTypeCell"
)

func Quote(value string) string {
	escaped := strings.ReplaceAll(value, `\`, `\\`)
	escaped = strings.ReplaceAll(escaped, `"`, `\"`)
	return `"` + escaped + `"`
}

func Format(format string, arguments ...string) string {
	var out strings.Builder
	next := 0
	for i := 0; i < len(format); i++ {
		if format[i] == '%' && i+1 < len(format) && format[i+1] == '@' {
			if next < len(arguments) {
				out.WriteString(Quote(arguments[next]))
				next++
			}
			i++
			continue
		}
		out.WriteByte(format[i])
	}
	return out.String()
}

func Predicate(format string, arguments ...string) By {
	return PredicateString(Format(format, arguments...))
}

func OfType(kind ElementType, predicate string) By {
	typed := "type == " + Quote(string(kind))
	if kind == Any {
		typed = ""
	}
	switch {
	case typed == "" && predicate == "":
		return PredicateString("TRUEPREDICATE")
	case typed == "":
		return PredicateString(predicate)
	case predicate == "":
		return PredicateString(typed)
	}
	return PredicateString(typed + " AND (" + predicate + ")")
}

func Named(kind ElementType, name string) By {
	return OfType(kind, Format("name == %@ OR label == %@", name, name))
}

func LabelContains(kind ElementType, text string) By {
	return OfType(kind, Format("label CONTAINS %@", text))
}

func LabelEquals(kind ElementType, text string) By {
	return OfType(kind, Format("label == %@", text))
}

func IdentifierBeginsWith(kind ElementType, prefix string) By {
	return OfType(kind, Format("name BEGINSWITH %@", prefix))
}

type Locator struct {
	session *Session
	parent  *Locator
	by      By
	index   int
}

func (s *Session) Locate(by By) *Locator {
	return &Locator{session: s, by: by}
}

func (l *Locator) Within(by By) *Locator {
	return &Locator{session: l.session, parent: l, by: by}
}

func (l *Locator) At(index int) *Locator {
	copy := *l
	copy.index = index
	return &copy
}

func (l *Locator) String() string {
	if l.parent != nil {
		return l.parent.String() + " > " + l.by.String()
	}
	return l.by.String()
}

func (l *Locator) Resolve() ([]*Element, error) {
	if l.parent == nil {
		return l.session.FindAll(l.by)
	}
	scopes, err := l.parent.Resolve()
	if err != nil {
		return nil, err
	}
	if len(scopes) == 0 {
		return nil, nil
	}
	return scopes[0].FindAll(l.by)
}

func (l *Locator) Element() (*Element, error) {
	elements, err := l.Resolve()
	if err != nil {
		return nil, err
	}
	if l.index >= len(elements) {
		return nil, &Error{Status: 404, Code: "no such element", Message: l.String(), Method: "POST", Path: "elements"}
	}
	return elements[l.index], nil
}

func (l *Locator) Count() (int, error) {
	elements, err := l.Resolve()
	return len(elements), err
}

func (l *Locator) Exists() (bool, error) {
	elements, err := l.Resolve()
	if err != nil {
		return false, err
	}
	return l.index < len(elements), nil
}

func (l *Locator) WaitForExistence(timeout time.Duration) (bool, error) {
	return Until(timeout, PollInterval, l.Exists)
}

func (l *Locator) WaitForNonExistence(timeout time.Duration) (bool, error) {
	return Until(timeout, PollInterval, func() (bool, error) {
		exists, err := l.Exists()
		return !exists, err
	})
}

func (l *Locator) WaitFor(timeout time.Duration, condition func(*Element) (bool, error)) (bool, error) {
	return Until(timeout, PollInterval, func() (bool, error) {
		element, err := l.Element()
		if err != nil {
			if isMissing(err) {
				return false, nil
			}
			return false, err
		}
		return condition(element)
	})
}

func isMissing(err error) bool {
	webdriverError, ok := err.(*Error)
	return ok && webdriverError.Code == "no such element"
}

func (l *Locator) with(action func(*Element) error) error {
	element, err := l.Element()
	if err != nil {
		return fmt.Errorf("%s: %w", l, err)
	}
	return action(element)
}

func (l *Locator) Tap() error {
	return l.with(func(e *Element) error { return e.Click() })
}

func (l *Locator) TypeText(text string) error {
	return l.with(func(e *Element) error { return e.SendKeys(text) })
}

func (l *Locator) Swipe(direction string) error {
	return l.with(func(e *Element) error { return e.Swipe(direction) })
}

func (l *Locator) PressFor(seconds float64) error {
	return l.with(func(e *Element) error { return e.TouchAndHold(seconds) })
}

func (l *Locator) TapAt(offsetX float64, offsetY float64) error {
	return l.with(func(e *Element) error { return e.TapAt(offsetX, offsetY) })
}

func (l *Locator) Label() (string, error) {
	var value string
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Attribute("label")
		return inner
	})
	return value, err
}

func (l *Locator) Value() (string, error) {
	var value string
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Attribute("value")
		return inner
	})
	return value, err
}

func (l *Locator) Identifier() (string, error) {
	var value string
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Attribute("name")
		return inner
	})
	return value, err
}

func (l *Locator) Enabled() (bool, error) {
	var value bool
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Enabled()
		return inner
	})
	return value, err
}

func (l *Locator) Displayed() (bool, error) {
	var value bool
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Displayed()
		return inner
	})
	return value, err
}

func (l *Locator) Frame() (Rect, error) {
	var value Rect
	err := l.with(func(e *Element) error {
		var inner error
		value, inner = e.Rect()
		return inner
	})
	return value, err
}

func (l *Locator) Hittable() (bool, error) {
	exists, err := l.Exists()
	if err != nil || !exists {
		return false, err
	}
	element, err := l.Element()
	if err != nil {
		return false, err
	}
	displayed, err := element.Displayed()
	if err != nil || !displayed {
		return false, err
	}
	frame, err := element.Rect()
	if err != nil {
		return false, err
	}
	window, err := l.session.WindowRect()
	if err != nil {
		return false, err
	}
	return frame.Width > 0 && frame.Height > 0 &&
		frame.MaxX() > 0 && frame.MaxY() > 0 &&
		frame.MinX() < window.Width && frame.MinY() < window.Height, nil
}
