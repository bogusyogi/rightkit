package webdriver

import (
	"net/http"
	"net/url"
)

type Element struct {
	session *Session
	ID      string
}

func (e *Element) path(suffix string) string {
	return e.session.path("/element/" + url.PathEscape(e.ID) + suffix)
}

func (e *Element) Click() error {
	return e.session.client.do(http.MethodPost, e.path("/click"), nil, nil)
}

func (e *Element) SendKeys(text string) error {
	return e.session.client.do(http.MethodPost, e.path("/value"), map[string]any{"text": text, "value": []string{text}}, nil)
}

func (e *Element) Clear() error {
	return e.session.client.do(http.MethodPost, e.path("/clear"), nil, nil)
}

func (e *Element) Text() (string, error) {
	var text string
	err := e.session.client.do(http.MethodGet, e.path("/text"), nil, &text)
	return text, err
}

func (e *Element) Attribute(name string) (string, error) {
	var value *string
	if err := e.session.client.do(http.MethodGet, e.path("/attribute/"+url.PathEscape(name)), nil, &value); err != nil {
		return "", err
	}
	if value == nil {
		return "", nil
	}
	return *value, nil
}

func (e *Element) Displayed() (bool, error) {
	var displayed bool
	err := e.session.client.do(http.MethodGet, e.path("/displayed"), nil, &displayed)
	return displayed, err
}

func (e *Element) Enabled() (bool, error) {
	var enabled bool
	err := e.session.client.do(http.MethodGet, e.path("/enabled"), nil, &enabled)
	return enabled, err
}

func (e *Element) Rect() (Rect, error) {
	var rect Rect
	err := e.session.client.do(http.MethodGet, e.path("/rect"), nil, &rect)
	return rect, err
}

func (e *Element) Screenshot() (string, error) {
	var encoded string
	err := e.session.client.do(http.MethodGet, e.path("/screenshot"), nil, &encoded)
	return encoded, err
}

func (e *Element) Swipe(direction string) error {
	return e.session.Mobile("swipe", map[string]any{"elementId": e.ID, "direction": direction}, nil)
}

func (e *Element) TouchAndHold(seconds float64) error {
	return e.session.Mobile("touchAndHold", map[string]any{"elementId": e.ID, "duration": seconds}, nil)
}

func (e *Element) TapAt(offsetX float64, offsetY float64) error {
	rect, err := e.Rect()
	if err != nil {
		return err
	}
	return e.session.TapPoint(rect.X+rect.Width*offsetX, rect.Y+rect.Height*offsetY)
}

func (e *Element) Find(by By) (*Element, error) {
	elements, err := e.FindAll(by)
	if err != nil {
		return nil, err
	}
	if len(elements) == 0 {
		return nil, &Error{Status: http.StatusNotFound, Code: "no such element", Message: by.String(), Method: http.MethodPost, Path: e.path("/elements")}
	}
	return elements[0], nil
}

func (e *Element) FindAll(by By) ([]*Element, error) {
	return e.session.findAt(e.path("/elements"), by)
}

func (s *Session) Find(by By) (*Element, error) {
	elements, err := s.FindAll(by)
	if err != nil {
		return nil, err
	}
	if len(elements) == 0 {
		return nil, &Error{Status: http.StatusNotFound, Code: "no such element", Message: by.String(), Method: http.MethodPost, Path: s.path("/elements")}
	}
	return elements[0], nil
}

func (s *Session) FindAll(by By) ([]*Element, error) {
	return s.findAt(s.path("/elements"), by)
}

func (s *Session) findAt(path string, by By) ([]*Element, error) {
	var found []map[string]string
	if err := s.client.do(http.MethodPost, path, map[string]any{"using": by.Using, "value": by.Value}, &found); err != nil {
		return nil, err
	}
	elements := make([]*Element, 0, len(found))
	for _, reference := range found {
		id := reference[elementKey]
		if id == "" {
			id = reference["ELEMENT"]
		}
		if id != "" {
			elements = append(elements, &Element{session: s, ID: id})
		}
	}
	return elements, nil
}
